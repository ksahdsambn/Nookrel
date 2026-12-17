#!/usr/bin/env python3
"""
Nookrel T156 100k-Row Structured Table & 100k-Object FTS5 Scale Benchmark Tool (PRD §14.2).

Zero external dependencies (Python 3 stdlib only). Supports 3 modes:
1. `--mode setup-schema`: Bootstraps owner (`t156owner`) + secondary member (`t156revokee`),
   creates main private project (owner + revokee) & control private project (owner only),
   creates 1 structured table with 50 fields and 5 indexed columns (`Title`, `Status`,
   `Region`, `PriorityScore`, `Amount` + `Col06..Col50`), logs in both users, and writes
   `<state.json>`.
2. `--mode bulk-seed-sqlite`: Runs offline on EC-22 while Nookrel is stopped. Inserts
   `--rows` (default 100,000) 50-field rows into `tbl_records` + `5 * rows` typed index
   entries into `tbl_typed_indexes` + `--search-objects` (default 100,000) searchable
   tasks/docs into `tasks`, `doc_documents`, and `search_index_items` (auto-populating
   `search_fts` via triggers with CJK bigram + English tokenization), checkpoints WAL,
   runs `ANALYZE`, and writes exact verified counts to `--out`.
3. `--mode bench-api`: Runs on EC-23 over persistent HTTP/1.1 keep-alive against EC-22:
   - 100k table first-screen API (`>= 110` samples, `p95 <= 3,000 ms`)
   - Indexed filter & sort across all 5 indexed columns (`>= 110` samples, `p95 <= 2,000 ms`)
   - 10,000-cell TSV import/paste lifecycle (`preview -> cancel -> commit -> rollback`)
   - 100k-object FTS5 bilingual keyword search (`>= 110` samples, `p95 <= 2,000 ms`)
   - Normal update searchable latency (`<= 60,000 ms`)
   - Immediate permission revocation denial (`pre_revoke_hits >= 1`, `post_revoke_hits == 0`)
"""

from __future__ import annotations

import argparse
import http.client
import json
import math
import os
import secrets
import socket
import sqlite3
import ssl
import sys
import time
import urllib.parse
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

STATUSES = ["active", "review", "pending", "done", "archived"]
REGIONS = ["us-east", "eu-west", "ap-south", "cn-north", "us-west"]
SEARCH_KEYWORDS: List[Tuple[str, str]] = [
    ("apollo", "量产核验"),
    ("zephyr", "基准搜索"),
    ("horizon", "并发测试"),
    ("cobalt", "数据归档"),
    ("meridian", "索引检索"),
]


def percentile(values: List[float], pct: float) -> Optional[float]:
    if not values:
        return None
    ordered = sorted(values)
    if len(ordered) == 1:
        return float(ordered[0])
    rank = (max(0.0, min(100.0, pct)) / 100.0) * (len(ordered) - 1)
    lo = int(math.floor(rank))
    hi = int(math.ceil(rank))
    if lo == hi:
        return float(ordered[lo])
    frac = rank - lo
    return float(ordered[lo] + (ordered[hi] - ordered[lo]) * frac)


def summarize_latencies(values: List[float]) -> Dict[str, Any]:
    if not values:
        return {
            "count": 0,
            "min": None,
            "avg": None,
            "p50": None,
            "p95": None,
            "p99": None,
            "max": None,
        }
    return {
        "count": len(values),
        "min": round(min(values), 3),
        "avg": round(sum(values) / len(values), 3),
        "p50": round(percentile(values, 50.0) or 0.0, 3),
        "p95": round(percentile(values, 95.0) or 0.0, 3),
        "p99": round(percentile(values, 99.0) or 0.0, 3),
        "max": round(max(values), 3),
    }


def is_cjk(ch: str) -> bool:
    cp = ord(ch)
    return (
        0x3400 <= cp <= 0x4DBF
        or 0x4E00 <= cp <= 0x9FFF
        or 0xF900 <= cp <= 0xFAFF
        or 0x20000 <= cp <= 0x2A6DF
    )


def tokenize_for_index(text: str) -> str:
    """1:1 mirror of `nookrel_adapters::search_index::tokenize_for_index`."""
    tokens: List[str] = []
    n = len(text)
    i = 0
    while i < n:
        ch = text[i]
        if is_cjk(ch):
            start = i
            while i < n and is_cjk(text[i]):
                i += 1
            run = text[start:i]
            for c in run:
                tokens.append(c)
            for j in range(len(run) - 1):
                tokens.append(run[j : j + 2])
        elif ch.isalnum():
            start = i
            while i < n and not is_cjk(text[i]) and (text[i].isalnum() or text[i] == "_"):
                i += 1
            word = text[start:i].lower()
            if word:
                tokens.append(word)
        else:
            i += 1
    return " ".join(tokens)


def write_json_atomic(path: Path, payload: Dict[str, Any], private_mode: bool = False) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = path.with_name(f"{path.name}.tmp.{os.getpid()}")
    tmp_path.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    if private_mode and os.name != "nt":
        try:
            os.chmod(tmp_path, 0o600)
        except OSError:
            pass
    os.replace(tmp_path, path)


class KeepAliveClient:
    """Persistent HTTP/1.1 keep-alive client bound to one authenticated session."""

    def __init__(
        self,
        base_url: str,
        timeout_secs: float = 15.0,
        cookie: Optional[str] = None,
        csrf_token: Optional[str] = None,
    ) -> None:
        parsed = urllib.parse.urlparse(base_url.rstrip("/"))
        self.scheme = parsed.scheme.lower()
        self.host = parsed.hostname or "127.0.0.1"
        self.port = parsed.port or (443 if self.scheme == "https" else 80)
        default_port = (self.scheme == "http" and self.port == 80) or (
            self.scheme == "https" and self.port == 443
        )
        self.origin = (
            f"{self.scheme}://{self.host}"
            if default_port
            else f"{self.scheme}://{self.host}:{self.port}"
        )
        self.timeout_secs = timeout_secs
        self.cookie = cookie
        self.csrf_token = csrf_token
        self._conn: Optional[http.client.HTTPConnection] = None

    def _ensure_conn(self) -> http.client.HTTPConnection:
        if self._conn is None:
            if self.scheme == "https":
                self._conn = http.client.HTTPSConnection(
                    self.host,
                    self.port,
                    timeout=self.timeout_secs,
                    context=ssl.create_default_context(),
                )
            else:
                self._conn = http.client.HTTPConnection(
                    self.host, self.port, timeout=self.timeout_secs
                )
        return self._conn

    def close(self) -> None:
        if self._conn is not None:
            try:
                self._conn.close()
            except OSError:
                pass
            self._conn = None

    def request(
        self,
        method: str,
        path: str,
        body_obj: Optional[Any] = None,
        raw_body: Optional[bytes] = None,
        content_type: Optional[str] = None,
        mutate: bool = False,
    ) -> Dict[str, Any]:
        method_u = method.upper()
        body_bytes: Optional[bytes] = raw_body
        headers: Dict[str, str] = {
            "Host": f"{self.host}:{self.port}",
            "Connection": "keep-alive",
            "Accept": "application/json",
        }
        if self.cookie:
            headers["Cookie"] = self.cookie
        if mutate or method_u in ("POST", "PUT", "PATCH", "DELETE"):
            headers["Origin"] = self.origin
            if self.csrf_token:
                headers["X-CSRF-Token"] = self.csrf_token
        if body_obj is not None:
            body_bytes = json.dumps(body_obj).encode("utf-8")
            headers["Content-Type"] = content_type or "application/json"
            headers["Content-Length"] = str(len(body_bytes))
        elif body_bytes is not None:
            headers["Content-Type"] = content_type or "application/octet-stream"
            headers["Content-Length"] = str(len(body_bytes))
        elif method_u in ("POST", "PUT", "PATCH"):
            headers["Content-Length"] = "0"

        for attempt in range(2):
            t0 = time.monotonic()
            try:
                conn = self._ensure_conn()
                conn.request(method_u, path, body=body_bytes, headers=headers)
                resp = conn.getresponse()
                raw = resp.read()
                elapsed_ms = (time.monotonic() - t0) * 1000.0
                if "close" in (resp.getheader("Connection") or "").lower():
                    self.close()
                text = raw.decode("utf-8", errors="replace")
                parsed_json: Any = None
                if raw:
                    try:
                        parsed_json = json.loads(text)
                    except ValueError:
                        parsed_json = None
                return {
                    "outcome": "ok",
                    "status": resp.status,
                    "latency_ms": elapsed_ms,
                    "json": parsed_json,
                    "text": text,
                    "set_cookie": resp.getheader("Set-Cookie"),
                    "error": None,
                }
            except (
                http.client.RemoteDisconnected,
                http.client.BadStatusLine,
                BrokenPipeError,
                ConnectionResetError,
            ) as exc:
                self.close()
                if attempt == 0:
                    continue
                return {
                    "outcome": "conn_error",
                    "status": None,
                    "latency_ms": (time.monotonic() - t0) * 1000.0,
                    "json": None,
                    "text": "",
                    "set_cookie": None,
                    "error": str(exc),
                }
            except (TimeoutError, socket.timeout) as exc:
                self.close()
                return {
                    "outcome": "timeout",
                    "status": None,
                    "latency_ms": (time.monotonic() - t0) * 1000.0,
                    "json": None,
                    "text": "",
                    "set_cookie": None,
                    "error": str(exc) or "request timed out",
                }
            except (OSError, http.client.HTTPException) as exc:
                self.close()
                is_to = "timed out" in str(exc).lower()
                return {
                    "outcome": "timeout" if is_to else "conn_error",
                    "status": None,
                    "latency_ms": (time.monotonic() - t0) * 1000.0,
                    "json": None,
                    "text": "",
                    "set_cookie": None,
                    "error": str(exc),
                }
        return {
            "outcome": "conn_error",
            "status": None,
            "latency_ms": 0.0,
            "json": None,
            "text": "",
            "set_cookie": None,
            "error": "exhausted retries",
        }


def extract_cookie(set_cookie_hdr: Optional[str]) -> Optional[str]:
    if not set_cookie_hdr:
        return None
    pair = set_cookie_hdr.split(";", 1)[0].strip()
    return pair if "=" in pair else None


def require_status(res: Dict[str, Any], expected: Tuple[int, ...], ctx: str) -> Any:
    if res["outcome"] != "ok" or res["status"] not in expected:
        raise RuntimeError(
            f"{ctx} failed: outcome={res['outcome']} status={res['status']} "
            f"error={res['error']} body={str(res['text'])[:320]}"
        )
    return res["json"]


# =============================================================================
# Mode 1: setup-schema (via real HTTP API)
# =============================================================================


def run_setup_schema(args: argparse.Namespace) -> int:
    if not args.base_url or not args.state_out:
        print("error: --base-url and --state-out are required for setup-schema", file=sys.stderr)
        return 2
    init_token = (
        args.init_token
        or os.environ.get("NOOKREL_OWNER_INIT_TOKEN")
        or f"t156-init-{secrets.token_hex(8)}"
    )
    owner_username = args.owner_username
    owner_password = args.owner_password or f"NkrOwner#{secrets.token_hex(6)}A1!"
    revokee_username = args.revokee_username
    revokee_password = args.revokee_password or f"NkrRev#{secrets.token_hex(6)}B2!"

    client = KeepAliveClient(args.base_url, timeout_secs=float(args.timeout_ms) / 1000.0)
    try:
        setup_res = client.request(
            "POST",
            "/api/v1/auth/setup",
            body_obj={
                "init_token": init_token,
                "team_name": "Nookrel T156 Scale Team",
                "admin_username": owner_username,
                "admin_password": owner_password,
                "visitor_locale": "zh-CN",
            },
            mutate=True,
        )
        require_status(setup_res, (201, 409), "POST /api/v1/auth/setup")

        login_res = client.request(
            "POST",
            "/api/v1/auth/login",
            body_obj={
                "identifier": owner_username,
                "password": owner_password,
                "visitor_locale": "zh-CN",
            },
            mutate=True,
        )
        login_json = require_status(login_res, (200,), "owner login")
        owner_cookie = extract_cookie(login_res["set_cookie"])
        if not owner_cookie:
            raise RuntimeError("owner login missing Set-Cookie")
        owner_csrf = str(login_json["csrf_token"])
        owner_user_uid = str(login_json["user"]["user_uid"])
        client.cookie = owner_cookie
        client.csrf_token = owner_csrf

        # Create revokee user
        rev_res = client.request(
            "POST",
            "/api/v1/auth/admin/users",
            body_obj={
                "username": revokee_username,
                "password": revokee_password,
                "team_role": "member",
                "locale": "zh-CN",
            },
            mutate=True,
        )
        rev_json = require_status(rev_res, (201,), "create revokee user")
        revokee_user_uid = str(rev_json["user_uid"])

        # Create main project & control private project
        p_res = client.request(
            "POST",
            "/api/v1/projects",
            body_obj={
                "name": "T156 Scale 100k Project",
                "description": "100k-row structured table & 100k-object FTS5 benchmark",
            },
            mutate=True,
        )
        project_uid = str(require_status(p_res, (201,), "create main project")["project"]["project_uid"])

        cp_res = client.request(
            "POST",
            "/api/v1/projects",
            body_obj={
                "name": "T156 Control Private Project",
                "description": "Owner-only control project",
            },
            mutate=True,
        )
        control_project_uid = str(
            require_status(cp_res, (201,), "create control project")["project"]["project_uid"]
        )

        # Grant revokee editor access on main project ONLY
        g_res = client.request(
            "POST",
            f"/api/v1/projects/{project_uid}/members",
            body_obj={
                "subject_uid": revokee_user_uid,
                "subject_kind": "human",
                "role": "editor",
                "granted_actions": "*",
            },
            mutate=True,
        )
        require_status(g_res, (200,), "grant revokee on main project")

        # Create 50-field, 5-indexed structured table
        fields_spec: List[Dict[str, Any]] = [
            {"name": "Title", "field_type": "text", "is_primary": True, "is_indexed": True},
            {"name": "Status", "field_type": "text", "is_indexed": True},
            {"name": "Region", "field_type": "text", "is_indexed": True},
            {"name": "PriorityScore", "field_type": "integer", "is_indexed": True},
            {"name": "Amount", "field_type": "decimal", "is_indexed": True},
        ]
        for idx in range(6, 51):
            fields_spec.append({"name": f"Col{idx:02d}", "field_type": "text", "is_indexed": False})

        tbl_res = client.request(
            "POST",
            f"/api/v1/projects/{project_uid}/tables",
            body_obj={
                "name": "Scale100kTable",
                "description": "100,000 rows x 50 fields x 5 indexes",
                "fields": fields_spec,
            },
            mutate=True,
        )
        tbl_obj = require_status(tbl_res, (201,), "create 50-field table")["table"]
        table_uid = str(tbl_obj["table_uid"])
        schema_version = int(tbl_obj.get("schema_version", 1))
        fields_out: List[Dict[str, Any]] = [
            {
                "field_uid": str(f["field_uid"]),
                "name": str(f["name"]),
                "field_type": str(f["field_type"]),
                "is_primary": bool(f.get("is_primary", False)),
                "is_indexed": bool(f.get("is_indexed", False)),
            }
            for f in tbl_obj["fields"]
        ]
        indexed_fields = [f for f in fields_out if f["is_indexed"]]
        if len(fields_out) != 50 or len(indexed_fields) != 5:
            raise RuntimeError(
                f"expected 50 fields and 5 indexed fields, got {len(fields_out)} and {len(indexed_fields)}"
            )

        # Log in revokee
        r_client = KeepAliveClient(args.base_url, timeout_secs=float(args.timeout_ms) / 1000.0)
        try:
            rl_res = r_client.request(
                "POST",
                "/api/v1/auth/login",
                body_obj={
                    "identifier": revokee_username,
                    "password": revokee_password,
                    "visitor_locale": "zh-CN",
                },
                mutate=True,
            )
            rl_json = require_status(rl_res, (200,), "revokee login")
            revokee_cookie = extract_cookie(rl_res["set_cookie"])
            if not revokee_cookie:
                raise RuntimeError("revokee login missing Set-Cookie")
            revokee_csrf = str(rl_json["csrf_token"])
        finally:
            r_client.close()

        state = {
            "schema_version": 1,
            "base_url": args.base_url.rstrip("/"),
            "owner_username": owner_username,
            "owner_password": owner_password,
            "owner_user_uid": owner_user_uid,
            "owner_cookie": owner_cookie,
            "owner_csrf": owner_csrf,
            "revokee_username": revokee_username,
            "revokee_password": revokee_password,
            "revokee_user_uid": revokee_user_uid,
            "revokee_cookie": revokee_cookie,
            "revokee_csrf": revokee_csrf,
            "project_uid": project_uid,
            "control_project_uid": control_project_uid,
            "table_uid": table_uid,
            "table_name": "Scale100kTable",
            "table_schema_version": schema_version,
            "fields": fields_out,
            "indexed_fields": indexed_fields,
        }
        write_json_atomic(Path(args.state_out), state, private_mode=True)
        print(
            json.dumps(
                {
                    "ok": True,
                    "mode": "setup-schema",
                    "project_uid": project_uid,
                    "table_uid": table_uid,
                    "fields_count": len(fields_out),
                    "indexed_fields_count": len(indexed_fields),
                },
                indent=2,
            )
        )
        return 0
    finally:
        client.close()


# =============================================================================
# Mode 2: bulk-seed-sqlite (offline on EC-22 while Nookrel is stopped)
# =============================================================================


def run_bulk_seed_sqlite(args: argparse.Namespace) -> int:
    if not args.db_path or not args.state:
        print("error: --db-path and --state are required for bulk-seed-sqlite", file=sys.stderr)
        return 2
    t0 = time.monotonic()
    state = json.loads(Path(args.state).read_text(encoding="utf-8"))
    target_rows = int(args.rows)
    target_search_objs = int(args.search_objects)
    project_uid = str(state["project_uid"])
    table_uid = str(state["table_uid"])
    owner_uid = str(state["owner_user_uid"])
    fields: List[Dict[str, Any]] = list(state["fields"])
    f_uids = [str(f["field_uid"]) for f in fields]
    if len(f_uids) != 50:
        raise RuntimeError(f"expected 50 fields in state.json, found {len(f_uids)}")

    # Precompute static filler suffix for Col06..Col50 (45 fields) so JSON building is ultra-fast
    filler_template = {f_uids[c]: f"v{c + 1:02d}" for c in range(5, 50)}
    filler_tail_json = json.dumps(filler_template, separators=(",", ":"))[1:]  # starts after '{'

    # Precompute tokenized keywords for search_index_items so 100k FTS5 inserts take ~3-6s
    kw_meta = [
        (en_kw, zh_kw, tokenize_for_index(f"{en_kw} {zh_kw}"))
        for en_kw, zh_kw in SEARCH_KEYWORDS
    ]

    seed_ts = int(time.time() * 1000) - 60_000
    conn = sqlite3.connect(args.db_path, timeout=30.0)
    try:
        conn.execute("PRAGMA foreign_keys = OFF;")
        conn.execute("PRAGMA synchronous = OFF;")
        conn.execute("PRAGMA journal_mode = WAL;")
        conn.execute("PRAGMA cache_size = -16384;")
        conn.execute("PRAGMA temp_store = MEMORY;")

        proj_row = conn.execute(
            "SELECT id FROM projects WHERE project_uid = ?", (project_uid,)
        ).fetchone()
        if not proj_row:
            raise RuntimeError(f"project {project_uid} not found in {args.db_path}")
        project_id = int(proj_row[0])

        tbl_row = conn.execute(
            "SELECT id FROM tbl_tables WHERE table_uid = ?", (table_uid,)
        ).fetchone()
        if not tbl_row:
            raise RuntimeError(f"table {table_uid} not found in {args.db_path}")
        table_id = int(tbl_row[0])

        fid_rows = conn.execute(
            "SELECT id, field_uid FROM tbl_fields WHERE table_id = ? AND deleted_at_ms IS NULL",
            (table_id,),
        ).fetchall()
        fid_by_uid = {str(r[1]): int(r[0]) for r in fid_rows}
        idx_fids = [fid_by_uid[f_uids[k]] for k in range(5)]

        # 1. Bulk-insert 100,000 rows into tbl_records + 500,000 rows into tbl_typed_indexes
        existing_rows = int(
            conn.execute(
                "SELECT COUNT(1) FROM tbl_records WHERE table_id = ? AND deleted_at_ms IS NULL",
                (table_id,),
            ).fetchone()[0]
        )
        rows_to_add = max(0, target_rows - existing_rows)
        next_rec_id = int(
            conn.execute("SELECT COALESCE(MAX(id), 0) FROM tbl_records").fetchone()[0]
        ) + 1

        f0, f1, f2, f3, f4 = f_uids[0], f_uids[1], f_uids[2], f_uids[3], f_uids[4]
        batch_size = 5000
        inserted = 0
        while inserted < rows_to_add:
            chunk_n = min(batch_size, rows_to_add - inserted)
            rec_batch: List[Tuple[Any, ...]] = []
            idx_batch: List[Tuple[Any, ...]] = []
            for j in range(chunk_n):
                seq = existing_rows + inserted + j + 1
                rid = next_rec_id + inserted + j
                ruid = f"rec-t156-{seq:06d}"
                title = f"Row {seq:06d} ScaleItem"
                st = STATUSES[seq % len(STATUSES)]
                rg = REGIONS[(seq // len(STATUSES)) % len(REGIONS)]
                score = seq
                amt_val = round(10.0 + (seq % 99990) * 1.05, 2)
                amt_str = f"{amt_val:.2f}"
                vals_json = (
                    f'{{"{f0}":"{title}","{f1}":"{st}","{f2}":"{rg}",'
                    f'"{f3}":{score},"{f4}":"{amt_str}",{filler_tail_json}'
                )
                rec_batch.append(
                    (rid, ruid, table_id, 1, seq, vals_json, owner_uid, owner_uid, seed_ts, seed_ts)
                )
                idx_batch.append((table_id, idx_fids[0], rid, title, None, None))
                idx_batch.append((table_id, idx_fids[1], rid, st, None, None))
                idx_batch.append((table_id, idx_fids[2], rid, rg, None, None))
                idx_batch.append((table_id, idx_fids[3], rid, str(score), float(score), score))
                idx_batch.append((table_id, idx_fids[4], rid, amt_str, amt_val, None))

            conn.execute("BEGIN")
            conn.executemany(
                """INSERT INTO tbl_records (
                    id, record_uid, table_id, version, position, values_json,
                    created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, deleted_at_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL)""",
                rec_batch,
            )
            conn.executemany(
                """INSERT INTO tbl_typed_indexes (
                    table_id, field_id, record_id, text_val, num_val, int_val
                ) VALUES (?, ?, ?, ?, ?, ?)""",
                idx_batch,
            )
            conn.execute("COMMIT")
            inserted += chunk_n

        # 2. Bulk-insert 100,000 searchable objects (50% tasks + 50% docs) + search_index_items (auto-FTS5!)
        tasks_n = target_search_objs // 2
        docs_n = target_search_objs - tasks_n

        # Seed tasks
        done_t = 0
        while done_t < tasks_n:
            chunk_n = min(batch_size, tasks_n - done_t)
            t_batch: List[Tuple[Any, ...]] = []
            s_batch: List[Tuple[Any, ...]] = []
            for j in range(chunk_n):
                seq = done_t + j + 1
                en_kw, zh_kw, kw_toks = kw_meta[seq % len(kw_meta)]
                tuid = f"tsk-t156-{seq:06d}"
                title = f"T156 Task {seq:06d} {en_kw} {zh_kw}"
                body = f"Scale task payload #{seq:06d} for {en_kw} {zh_kw}"
                title_toks = f"t156 task {seq:06d} {kw_toks}"
                body_toks = f"scale task payload {seq:06d} for {kw_toks}"
                t_batch.append(
                    (tuid, project_id, title, body, owner_uid, owner_uid, seed_ts, seed_ts)
                )
                s_batch.append(
                    (
                        f"task:{tuid}",
                        "task",
                        tuid,
                        "",
                        project_id,
                        project_uid,
                        1,
                        f"task:{tuid}",
                        title,
                        body,
                        title_toks,
                        body_toks,
                        owner_uid,
                        seed_ts,
                        1,
                        seed_ts,
                    )
                )
            conn.execute("BEGIN")
            conn.executemany(
                """INSERT INTO tasks (
                    task_uid, project_id, title, description,
                    created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)""",
                t_batch,
            )
            conn.executemany(
                """INSERT OR REPLACE INTO search_index_items (
                    item_key, resource_type, resource_uid, parent_uid, project_id, project_uid,
                    content_version, location_anchor, title_raw, body_raw, title_tokens, body_tokens,
                    author_uid, updated_at_ms, index_version, indexed_at_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)""",
                s_batch,
            )
            conn.execute("COMMIT")
            done_t += chunk_n

        # Seed docs
        done_d = 0
        while done_d < docs_n:
            chunk_n = min(batch_size, docs_n - done_d)
            d_batch: List[Tuple[Any, ...]] = []
            s_batch = []
            for j in range(chunk_n):
                seq = done_d + j + 1
                en_kw, zh_kw, kw_toks = kw_meta[seq % len(kw_meta)]
                duid = f"doc-t156-{seq:06d}"
                title = f"T156 Doc {seq:06d} {en_kw} {zh_kw}"
                body = f"Scale document body #{seq:06d} for {en_kw} {zh_kw}"
                title_toks = f"t156 doc {seq:06d} {kw_toks}"
                body_toks = f"scale document body {seq:06d} for {kw_toks}"
                d_batch.append(
                    (duid, project_id, title, 1, body, owner_uid, owner_uid, seed_ts, seed_ts)
                )
                s_batch.append(
                    (
                        f"doc:{duid}:root",
                        "doc",
                        duid,
                        duid,
                        project_id,
                        project_uid,
                        1,
                        f"doc:{duid}",
                        title,
                        body,
                        title_toks,
                        body_toks,
                        owner_uid,
                        seed_ts,
                        1,
                        seed_ts,
                    )
                )
            conn.execute("BEGIN")
            conn.executemany(
                """INSERT INTO doc_documents (
                    doc_uid, project_id, title, current_version, plain_text,
                    created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)""",
                d_batch,
            )
            conn.executemany(
                """INSERT OR REPLACE INTO search_index_items (
                    item_key, resource_type, resource_uid, parent_uid, project_id, project_uid,
                    content_version, location_anchor, title_raw, body_raw, title_tokens, body_tokens,
                    author_uid, updated_at_ms, index_version, indexed_at_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)""",
                s_batch,
            )
            conn.execute("COMMIT")
            done_d += chunk_n

        # Set sync watermark ahead of seed_ts so delta incremental sync activates immediately
        conn.execute("BEGIN")
        conn.execute(
            "UPDATE search_index_meta SET last_sync_at_ms = ?, last_rebuilt_at_ms = ? WHERE id = 1",
            (seed_ts + 5_000, seed_ts + 5_000),
        )
        conn.execute("COMMIT")

        conn.execute("PRAGMA synchronous = FULL;")
        conn.execute("PRAGMA foreign_keys = ON;")
        conn.execute("ANALYZE;")
        conn.execute("PRAGMA wal_checkpoint(TRUNCATE);")

        # Verify exact counts
        rows_total = int(
            conn.execute(
                "SELECT COUNT(1) FROM tbl_records WHERE table_id = ? AND deleted_at_ms IS NULL",
                (table_id,),
            ).fetchone()[0]
        )
        fields_count = int(
            conn.execute(
                "SELECT COUNT(1) FROM tbl_fields WHERE table_id = ? AND deleted_at_ms IS NULL",
                (table_id,),
            ).fetchone()[0]
        )
        indexed_fields_count = int(
            conn.execute(
                "SELECT COUNT(1) FROM tbl_fields WHERE table_id = ? AND deleted_at_ms IS NULL AND (is_indexed = 1 OR is_unique = 1)",
                (table_id,),
            ).fetchone()[0]
        )
        typed_index_rows_total = int(
            conn.execute(
                "SELECT COUNT(1) FROM tbl_typed_indexes WHERE table_id = ?",
                (table_id,),
            ).fetchone()[0]
        )
        search_objects_total = int(
            conn.execute("SELECT COUNT(1) FROM search_index_items").fetchone()[0]
        )
        fts_rows_total = int(
            conn.execute("SELECT COUNT(1) FROM search_fts").fetchone()[0]
        )
        db_bytes = Path(args.db_path).stat().st_size

        elapsed = round(time.monotonic() - t0, 3)
        report = {
            "ok": rows_total >= target_rows
            and fields_count == 50
            and indexed_fields_count == 5
            and typed_index_rows_total >= target_rows * 5
            and search_objects_total >= target_search_objs
            and fts_rows_total >= target_search_objs,
            "mode": "bulk-seed-sqlite",
            "seed_duration_secs": elapsed,
            "rows_total": rows_total,
            "fields_count": fields_count,
            "indexed_fields_count": indexed_fields_count,
            "typed_index_rows_total": typed_index_rows_total,
            "search_objects_total": search_objects_total,
            "fts_rows_total": fts_rows_total,
            "db_bytes": db_bytes,
            "db_mib": round(db_bytes / (1024.0 * 1024.0), 2),
        }
        if args.out:
            write_json_atomic(Path(args.out), report)
        else:
            print(json.dumps(report, indent=2))
        return 0 if report["ok"] else 1
    finally:
        conn.close()


# =============================================================================
# Mode 3: bench-api (runs on EC-23 against live EC-22 over keep-alive HTTP)
# =============================================================================


def _get_table_row_count(client: KeepAliveClient, puid: str, tuid: str) -> int:
    res = client.request("GET", f"/api/v1/projects/{puid}/tables/{tuid}/stats")
    data = require_status(res, (200,), "GET table stats")
    return int(data["stats"]["record_rows"])


def _upload_tsv_bytes(
    client: KeepAliveClient, puid: str, filename: str, payload: bytes
) -> Tuple[str, str]:
    init_res = client.request(
        "POST",
        f"/api/v1/projects/{puid}/uploads",
        body_obj={
            "file_name": filename,
            "declared_mime": "text/tab-separated-values",
            "total_size_bytes": len(payload),
            "chunk_size_bytes": max(len(payload), 1024),
        },
        mutate=True,
    )
    suid = str(require_status(init_res, (201,), "create upload session")["session_uid"])
    ch_res = client.request(
        "PUT",
        f"/api/v1/projects/{puid}/uploads/{suid}/chunks/0",
        raw_body=payload,
        content_type="application/octet-stream",
        mutate=True,
    )
    require_status(ch_res, (200,), "upload chunk 0")
    comp_res = client.request(
        "POST",
        f"/api/v1/projects/{puid}/uploads/{suid}/complete",
        mutate=True,
    )
    comp = require_status(comp_res, (200,), "complete upload")
    return (str(comp["file_uid"]), str(comp["version_uid"]))


def _run_10k_cell_paste_api_flow(
    client: KeepAliveClient,
    puid: str,
    tuid: str,
    table_name: str,
    fields: List[Dict[str, Any]],
) -> Dict[str, Any]:
    """
    Execute genuine 10,000-cell (1,000 rows x 10 columns) TSV import lifecycle:
    preview -> cancel (0 writes) -> preview -> publish (commit +1000 rows) -> rollback (restore exact count).
    """
    cols = fields[:10]
    rows_n = 1000
    cols_n = len(cols)
    total_cells = rows_n * cols_n
    tag = secrets.token_hex(4)

    lines = ["\t".join(c["name"] for c in cols)]
    for r in range(1, rows_n + 1):
        row_vals = [
            f"Paste10k-{tag}-{r:04d}",
            STATUSES[r % len(STATUSES)],
            REGIONS[r % len(REGIONS)],
            str(200000 + r),
            f"{(500.0 + r * 0.25):.2f}",
            f"p06-{r}",
            f"p07-{r}",
            f"p08-{r}",
            f"p09-{r}",
            f"p10-{r}",
        ]
        lines.append("\t".join(row_vals))
    tsv_bytes = ("\n".join(lines) + "\n").encode("utf-8")

    before_rows = _get_table_row_count(client, puid, tuid)
    file_uid, ver_uid = _upload_tsv_bytes(client, puid, f"t156_paste_10k_{tag}.tsv", tsv_bytes)

    mapping_body = {
        "regions": [
            {
                "sheet_name": "Sheet1",
                "range": None,
                "header_row_1based": 1,
                "target_table_name": table_name,
                "target_table_uid": tuid,
                "unique_key_columns": [],
                "columns": [
                    {
                        "source_col_index": i,
                        "source_header": c["name"],
                        "target_field_name": c["name"],
                        "target_field_uid": c["field_uid"],
                        "target_field_type": c["field_type"],
                        "currency_code": None,
                        "skip": False,
                    }
                    for i, c in enumerate(cols)
                ],
            }
        ],
        "unverified_formula_policy": None,
        "encoding": "utf-8",
        "delimiter": "\t",
    }

    def _prepare_session() -> Tuple[str, Dict[str, Any]]:
        s_res = client.request(
            "POST",
            f"/api/v1/projects/{puid}/import-sessions",
            body_obj={
                "source_kind": "file",
                "source_file_uid": file_uid,
                "source_version_uid": ver_uid,
                "source_format": "csv",
                "target_mode": "existing_table",
                "target_table_uid": tuid,
                "target_table_name": table_name,
            },
            mutate=True,
        )
        sid = str(require_status(s_res, (201,), "create import session")["session_uid"])
        insp_res = client.request(
            "POST",
            f"/api/v1/projects/{puid}/import-sessions/{sid}/inspect",
            body_obj={"delimiter": "\t", "sample_limit": 10},
            mutate=True,
        )
        insp = require_status(insp_res, (200,), "inspect import session")
        # Align sheet_name with inspected region name (handles both direct report & wrapped envelope)
        insp_regions = insp.get("regions") or insp.get("inspection", {}).get("regions", [])
        if insp_regions:
            mapping_body["regions"][0]["sheet_name"] = str(insp_regions[0]["sheet_name"])
        map_res = client.request(
            "PUT",
            f"/api/v1/projects/{puid}/import-sessions/{sid}/mapping",
            body_obj=mapping_body,
            mutate=True,
        )
        require_status(map_res, (200,), "save import mapping")
        plan_res = client.request(
            "POST",
            f"/api/v1/projects/{puid}/import-sessions/{sid}/plan",
            body_obj={"import_mode": "append"},
            mutate=True,
        )
        plan_out = require_status(plan_res, (200,), "generate import plan")
        return (sid, plan_out["plan"])

    # Phase A: Preview -> Cancel (zero writes)
    t_prev0 = time.monotonic()
    sid1, plan1 = _prepare_session()
    preview_ms = round((time.monotonic() - t_prev0) * 1000.0, 2)
    plan1_summary = plan1.get("total_summary", {})
    rows_after_preview = _get_table_row_count(client, puid, tuid)

    cancel_res = client.request(
        "POST", f"/api/v1/projects/{puid}/import-sessions/{sid1}/cancel", mutate=True
    )
    require_status(cancel_res, (200,), "cancel import session")
    rows_after_cancel = _get_table_row_count(client, puid, tuid)

    # Phase B: Preview -> Publish (commit) -> Rollback (recover)
    sid2, _plan2 = _prepare_session()
    t_pub0 = time.monotonic()
    pub_res = client.request(
        "POST",
        f"/api/v1/projects/{puid}/import-sessions/{sid2}/publish",
        body_obj={"allow_partial_valid": False, "locale": "en"},
        mutate=True,
    )
    pub_ms = round((time.monotonic() - t_pub0) * 1000.0, 2)
    pub_out = require_status(pub_res, (200,), "publish import session")
    pub_created = int(pub_out.get("report", {}).get("created_count", 0))
    rows_after_publish = _get_table_row_count(client, puid, tuid)

    t_rb0 = time.monotonic()
    rb_res = client.request(
        "POST", f"/api/v1/projects/{puid}/import-sessions/{sid2}/rollback", mutate=True
    )
    rb_ms = round((time.monotonic() - t_rb0) * 1000.0, 2)
    rb_out = require_status(rb_res, (200,), "rollback import session")
    rb_reverted = int(rb_out.get("rollback", rb_out).get("reverted_count", 0))
    rb_conflicts = int(rb_out.get("rollback", rb_out).get("conflict_count", -1))
    rows_after_rollback = _get_table_row_count(client, puid, tuid)

    preview_ok = (
        int(plan1_summary.get("create_count", 0)) == rows_n
        and int(plan1_summary.get("error_count", 0)) == 0
        and rows_after_preview == before_rows
    )
    cancel_ok = rows_after_cancel == before_rows
    commit_ok = pub_created == rows_n and rows_after_publish == before_rows + rows_n
    rollback_ok = (
        rb_reverted == rows_n and rb_conflicts == 0 and rows_after_rollback == before_rows
    )

    return {
        "ok": preview_ok and cancel_ok and commit_ok and rollback_ok,
        "rows": rows_n,
        "cols": cols_n,
        "total_cells": total_cells,
        "before_rows": before_rows,
        "rows_after_preview": rows_after_preview,
        "rows_after_cancel": rows_after_cancel,
        "rows_after_publish": rows_after_publish,
        "rows_after_rollback": rows_after_rollback,
        "preview_ms": preview_ms,
        "publish_ms": pub_ms,
        "rollback_ms": rb_ms,
        "preview_ok": preview_ok,
        "cancel_ok": cancel_ok,
        "commit_ok": commit_ok,
        "rollback_ok": rollback_ok,
    }


def run_bench_api(args: argparse.Namespace) -> int:
    if not args.base_url or not args.state:
        print("error: --base-url and --state are required for bench-api", file=sys.stderr)
        return 2
    state = json.loads(Path(args.state).read_text(encoding="utf-8"))
    min_samples = max(10, int(args.min_samples))
    timeout_secs = float(args.timeout_ms) / 1000.0
    puid = str(state["project_uid"])
    tuid = str(state["table_uid"])
    table_name = str(state.get("table_name", "Scale100kTable"))
    fields: List[Dict[str, Any]] = list(state["fields"])
    indexed_fields: List[Dict[str, Any]] = list(state["indexed_fields"])

    owner = KeepAliveClient(
        args.base_url,
        timeout_secs=timeout_secs,
        cookie=state["owner_cookie"],
        csrf_token=state["owner_csrf"],
    )
    revokee = KeepAliveClient(
        args.base_url,
        timeout_secs=timeout_secs,
        cookie=state["revokee_cookie"],
        csrf_token=state["revokee_csrf"],
    )
    try:
        # 1. 100k Table First-Screen API (>= min_samples)
        tfs_lats: List[float] = []
        tfs_ok = 0
        tfs_to = 0
        tfs_err = 0
        for _ in range(min_samples):
            res = owner.request("GET", f"/api/v1/projects/{puid}/tables/{tuid}/records?limit=50")
            if (
                res["outcome"] == "ok"
                and res["status"] == 200
                and isinstance(res["json"], dict)
                and len(res["json"].get("records", [])) == 50
            ):
                tfs_ok += 1
                tfs_lats.append(float(res["latency_ms"]))
            elif res["outcome"] == "timeout":
                tfs_to += 1
            else:
                tfs_err += 1
        tfs_sum = summarize_latencies(tfs_lats)
        tfs_fail_pct = round((tfs_to + tfs_err) / min_samples * 100.0, 3)
        table_first_screen = {
            "ok": tfs_ok >= min_samples
            and tfs_to == 0
            and tfs_err == 0
            and tfs_sum["p95"] is not None
            and tfs_sum["p95"] <= 3000.0,
            "total_requests": min_samples,
            "ok_count": tfs_ok,
            "timeout_count": tfs_to,
            "error_count": tfs_err,
            "failure_rate_pct": tfs_fail_pct,
            "latency_ms": tfs_sum,
        }

        # 2. Indexed Filter & Sort across ALL 5 indexed columns (>= min_samples)
        # Scale range predicates dynamically to total_rows (supports both --smoke and full 100k!)
        live_total_rows = _get_table_row_count(owner, puid, tuid)
        mid_row = max(1, live_total_rows // 2)
        mid_title = f"Row {mid_row:06d}"
        mid_amount = round(10.0 + (mid_row % 99990) * 0.5, 2)

        f_title = indexed_fields[0]["field_uid"]
        f_status = indexed_fields[1]["field_uid"]
        f_region = indexed_fields[2]["field_uid"]
        f_score = indexed_fields[3]["field_uid"]
        f_amount = indexed_fields[4]["field_uid"]
        indexed_queries: List[Tuple[str, Dict[str, Any]]] = [
            (
                "title_gte_sort_asc",
                {
                    "filter": {
                        "logic": "and",
                        "nodes": [
                            {
                                "kind": "condition",
                                "field_uid": f_title,
                                "operator": "gte",
                                "value": mid_title,
                            }
                        ],
                    },
                    "sorts": [{"field_uid": f_title, "direction": "asc", "nulls_last": True}],
                    "limit": 50,
                },
            ),
            (
                "status_eq_score_desc",
                {
                    "filter": {
                        "logic": "and",
                        "nodes": [
                            {
                                "kind": "condition",
                                "field_uid": f_status,
                                "operator": "eq",
                                "value": "active",
                            }
                        ],
                    },
                    "sorts": [{"field_uid": f_score, "direction": "desc", "nulls_last": True}],
                    "limit": 50,
                },
            ),
            (
                "region_eq_amount_desc",
                {
                    "filter": {
                        "logic": "and",
                        "nodes": [
                            {
                                "kind": "condition",
                                "field_uid": f_region,
                                "operator": "eq",
                                "value": "eu-west",
                            }
                        ],
                    },
                    "sorts": [{"field_uid": f_amount, "direction": "desc", "nulls_last": True}],
                    "limit": 50,
                },
            ),
            (
                "score_range_sort_desc",
                {
                    "filter": {
                        "logic": "and",
                        "nodes": [
                            {
                                "kind": "condition",
                                "field_uid": f_score,
                                "operator": "gte",
                                "value": mid_row,
                            }
                        ],
                    },
                    "sorts": [{"field_uid": f_score, "direction": "desc", "nulls_last": True}],
                    "limit": 50,
                },
            ),
            (
                "amount_gte_sort_asc",
                {
                    "filter": {
                        "logic": "and",
                        "nodes": [
                            {
                                "kind": "condition",
                                "field_uid": f_amount,
                                "operator": "gte",
                                "value": mid_amount,
                            }
                        ],
                    },
                    "sorts": [{"field_uid": f_amount, "direction": "asc", "nulls_last": True}],
                    "limit": 50,
                },
            ),
        ]

        ifs_lats: List[float] = []
        ifs_ok = 0
        ifs_to = 0
        ifs_err = 0
        for i in range(min_samples):
            _qname, qbody = indexed_queries[i % len(indexed_queries)]
            res = owner.request(
                "POST",
                f"/api/v1/projects/{puid}/tables/{tuid}/records/query",
                body_obj=qbody,
                mutate=True,
            )
            if (
                res["outcome"] == "ok"
                and res["status"] == 200
                and isinstance(res["json"], dict)
                and len(res["json"].get("records", [])) > 0
            ):
                ifs_ok += 1
                ifs_lats.append(float(res["latency_ms"]))
            elif res["outcome"] == "timeout":
                ifs_to += 1
            else:
                ifs_err += 1
        ifs_sum = summarize_latencies(ifs_lats)
        ifs_fail_pct = round((ifs_to + ifs_err) / min_samples * 100.0, 3)
        indexed_filter_sort = {
            "ok": ifs_ok >= min_samples
            and ifs_to == 0
            and ifs_err == 0
            and ifs_sum["p95"] is not None
            and ifs_sum["p95"] <= 2000.0,
            "total_requests": min_samples,
            "ok_count": ifs_ok,
            "timeout_count": ifs_to,
            "error_count": ifs_err,
            "failure_rate_pct": ifs_fail_pct,
            "indexed_columns_tested": len(indexed_queries),
            "latency_ms": ifs_sum,
        }

        # 3. 10,000-Cell Paste API Flow (preview -> cancel -> commit -> rollback)
        paste_10k_cells = _run_10k_cell_paste_api_flow(owner, puid, tuid, table_name, fields)

        # 4. 100k-Object FTS5 Bilingual Keyword Search (>= min_samples)
        search_terms = [kw for pair in SEARCH_KEYWORDS for kw in pair]  # 10 mixed en + zh-CN terms
        fts_lats: List[float] = []
        fts_ok = 0
        fts_to = 0
        fts_err = 0
        for i in range(min_samples):
            term = search_terms[i % len(search_terms)]
            q_enc = urllib.parse.quote(term, safe="")
            res = owner.request("GET", f"/api/v1/search?q={q_enc}&project_uid={puid}&limit=20")
            if (
                res["outcome"] == "ok"
                and res["status"] == 200
                and isinstance(res["json"], dict)
                and len(res["json"].get("hits", [])) >= 1
            ):
                fts_ok += 1
                fts_lats.append(float(res["latency_ms"]))
            elif res["outcome"] == "timeout":
                fts_to += 1
            else:
                fts_err += 1
        fts_sum = summarize_latencies(fts_lats)
        fts_fail_pct = round((fts_to + fts_err) / min_samples * 100.0, 3)
        fts5_search_100k = {
            "ok": fts_ok >= min_samples
            and fts_to == 0
            and fts_err == 0
            and fts_sum["p95"] is not None
            and fts_sum["p95"] <= 2000.0,
            "total_requests": min_samples,
            "ok_count": fts_ok,
            "timeout_count": fts_to,
            "error_count": fts_err,
            "failure_rate_pct": fts_fail_pct,
            "latency_ms": fts_sum,
        }

        # 5. Normal Update Searchable <= 60s (fresh doc + fresh record!)
        fresh_tok_doc = f"T156FRESH{secrets.token_hex(4).upper()}"
        fresh_tok_rec = f"T156REC{secrets.token_hex(4).upper()}"

        t_doc0 = time.monotonic()
        d_res = owner.request(
            "POST",
            f"/api/v1/projects/{puid}/docs",
            body_obj={
                "title": f"Fresh Update Doc {fresh_tok_doc}",
                "blocks": [
                    {
                        "block_uid": f"blk-{fresh_tok_doc.lower()}",
                        "block_type": "paragraph",
                        "content_json": {"text": f"Immediate searchable body {fresh_tok_doc}"},
                    }
                ],
            },
            mutate=True,
        )
        require_status(d_res, (201,), "create fresh searchable doc")
        doc_found = False
        doc_elapsed_ms = 999999.0
        while (time.monotonic() - t_doc0) < 60.0:
            sr = owner.request("GET", f"/api/v1/search?q={fresh_tok_doc}&project_uid={puid}&limit=5")
            if sr["outcome"] == "ok" and sr["status"] == 200 and len((sr["json"] or {}).get("hits", [])) >= 1:
                doc_found = True
                doc_elapsed_ms = round((time.monotonic() - t_doc0) * 1000.0, 2)
                break
            time.sleep(0.2)

        t_rec0 = time.monotonic()
        r_res = owner.request(
            "POST",
            f"/api/v1/projects/{puid}/tables/{tuid}/records",
            body_obj={
                "values": {
                    f_title: f"Fresh Record {fresh_tok_rec}",
                    f_status: "active",
                    f_region: "us-east",
                    f_score: 999999,
                    f_amount: "1234.56",
                }
            },
            mutate=True,
        )
        rec_created = require_status(r_res, (201,), "create fresh searchable record")["record"]
        rec_uid_tmp = str(rec_created["record_uid"])
        rec_found = False
        rec_elapsed_ms = 999999.0
        while (time.monotonic() - t_rec0) < 60.0:
            sr = owner.request("GET", f"/api/v1/search?q={fresh_tok_rec}&project_uid={puid}&limit=5")
            if sr["outcome"] == "ok" and sr["status"] == 200 and len((sr["json"] or {}).get("hits", [])) >= 1:
                rec_found = True
                rec_elapsed_ms = round((time.monotonic() - t_rec0) * 1000.0, 2)
                break
            time.sleep(0.2)

        # Clean up temporary probe record so table stays at exact seeded row count for browser bench
        owner.request(
            "DELETE",
            f"/api/v1/projects/{puid}/tables/{tuid}/records/{rec_uid_tmp}",
            body_obj={},
            mutate=True,
        )

        max_update_ms = max(doc_elapsed_ms, rec_elapsed_ms)
        update_searchable = {
            "ok": doc_found and rec_found and max_update_ms <= 60000.0,
            "doc_found": doc_found,
            "doc_elapsed_ms": doc_elapsed_ms,
            "record_found": rec_found,
            "record_elapsed_ms": rec_elapsed_ms,
            "elapsed_ms": max_update_ms,
        }

        # 6. Immediate Permission Revocation Denial (0 leaked hits)
        pre_res = revokee.request("GET", f"/api/v1/search?q=apollo&project_uid={puid}&limit=10")
        pre_json = require_status(pre_res, (200,), "revokee pre-revoke search")
        pre_hits = len(pre_json.get("hits", []))

        rm_res = owner.request(
            "POST",
            f"/api/v1/projects/{puid}/members/remove",
            body_obj={"subject_uid": str(state["revokee_user_uid"])},
            mutate=True,
        )
        require_status(rm_res, (200,), "remove revokee from project")

        post_res = revokee.request("GET", "/api/v1/search?q=apollo&limit=10")
        post_json = require_status(post_res, (200,), "revokee post-revoke search")
        post_hits = len(post_json.get("hits", []))
        revocation_denial = {
            "ok": pre_hits >= 1 and post_hits == 0,
            "pre_revoke_hits": pre_hits,
            "post_revoke_hits": post_hits,
            "leaked_hits": post_hits,
        }

        all_ok = (
            table_first_screen["ok"]
            and indexed_filter_sort["ok"]
            and paste_10k_cells["ok"]
            and fts5_search_100k["ok"]
            and update_searchable["ok"]
            and revocation_denial["ok"]
        )
        report = {
            "schema_version": 1,
            "mode": "bench-api",
            "base_url": args.base_url.rstrip("/"),
            "min_samples": min_samples,
            "ok": all_ok,
            "table_first_screen": table_first_screen,
            "indexed_filter_sort": indexed_filter_sort,
            "paste_10k_cells": paste_10k_cells,
            "fts5_search_100k": fts5_search_100k,
            "update_searchable": update_searchable,
            "revocation_denial": revocation_denial,
        }
        if args.out:
            write_json_atomic(Path(args.out), report)
        else:
            print(json.dumps(report, indent=2))
        return 0 if all_ok else 1
    finally:
        owner.close()
        revokee.close()


def build_arg_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        description="Nookrel T156 100k-row structured table & 100k-object FTS5 benchmark tool."
    )
    p.add_argument(
        "--mode",
        choices=["setup-schema", "bulk-seed-sqlite", "bench-api"],
        required=True,
        help="Execution mode",
    )
    p.add_argument("--base-url", type=str, default=None, help="Nookrel HTTP base URL")
    p.add_argument("--init-token", type=str, default=None, help="NOOKREL_OWNER_INIT_TOKEN")
    p.add_argument("--owner-username", type=str, default="t156owner", help="Owner username")
    p.add_argument("--owner-password", type=str, default=None, help="Optional owner password")
    p.add_argument("--revokee-username", type=str, default="t156revokee", help="Revokee username")
    p.add_argument("--revokee-password", type=str, default=None, help="Optional revokee password")
    p.add_argument("--state-out", type=str, default=None, help="Output state JSON path for setup-schema")

    p.add_argument("--db-path", type=str, default=None, help="Path to SQLite nookrel.db for bulk-seed-sqlite")
    p.add_argument("--state", type=str, default=None, help="Path to state.json")
    p.add_argument("--rows", type=int, default=100000, help="Target structured table rows (default: 100000)")
    p.add_argument(
        "--search-objects",
        type=int,
        default=100000,
        help="Target searchable FTS5 objects (default: 100000)",
    )

    p.add_argument("--min-samples", type=int, default=110, help="Min API samples per metric (default: 110)")
    p.add_argument("--timeout-ms", type=int, default=15000, help="Per-request timeout in ms (default: 15000)")
    p.add_argument("--out", type=str, default=None, help="Output JSON report path")
    return p


def main(argv: Optional[List[str]] = None) -> int:
    parser = build_arg_parser()
    args = parser.parse_args(argv)
    if args.mode == "setup-schema":
        return run_setup_schema(args)
    if args.mode == "bulk-seed-sqlite":
        return run_bulk_seed_sqlite(args)
    return run_bench_api(args)


if __name__ == "__main__":
    sys.exit(main())
