#!/usr/bin/env python3
"""
Nookrel T155 Multi-Identity Baseline Workload Driver (PRD §14.2).

Zero external dependencies (Python 3 stdlib only). Runs on EC-23 against EC-22
(Native Linux or Docker single-container) with persistent HTTP/1.1 keep-alive
connections per simulated user:
- `--mode seed`: Bootstraps owner, creates N members sequentially (respecting
  BoundedArgon2Hasher(1, 32)), creates M private projects, assigns active users
  + disjoint unauthorized foreign projects, seeds tasks/docs/tables + records
  via batch API, logs in active users sequentially, persists session state.
- `--mode daily-1u`: 1 logged-in user cycling through projects, task updates,
  document saves (with edit lease + version), and table record pagination.
- `--mode daily-5u`: 5 concurrent logged-in users running the daily workflow.
- `--mode mixed-30a`: 30 concurrent active identities across 100 members &
  100 projects running ~75% reads / ~25% writes + periodic cross-project
  unauthorized access probes + stale-version idempotency probes + post-run
  readback consistency audit (zero auth bypass, zero data loss, zero duplicate
  commits).
"""

from __future__ import annotations

import argparse
import http.client
import json
import math
import os
import random
import secrets
import signal
import socket
import ssl
import sys
import threading
import time
import urllib.parse
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple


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


def summarize_op_records(records: List[Dict[str, Any]], duration_secs: float) -> Dict[str, Any]:
    total = len(records)
    ok_lats: List[float] = []
    ok_count = 0
    timeout_count = 0
    http_error_count = 0
    conn_error_count = 0
    by_op: Dict[str, Dict[str, int]] = {}
    sample_errors: List[Dict[str, Any]] = []

    for r in records:
        op = str(r.get("op", "unknown"))
        bucket = by_op.setdefault(op, {"total": 0, "ok": 0, "failed": 0})
        bucket["total"] += 1
        outcome = r["outcome"]
        if outcome == "ok":
            ok_count += 1
            bucket["ok"] += 1
            ok_lats.append(float(r["latency_ms"]))
        else:
            bucket["failed"] += 1
            if outcome == "timeout":
                timeout_count += 1
            elif outcome == "http_error":
                http_error_count += 1
            else:
                conn_error_count += 1
            if len(sample_errors) < 12:
                sample_errors.append(
                    {
                        "op": op,
                        "outcome": outcome,
                        "status": r.get("status"),
                        "error": r.get("error"),
                    }
                )

    error_count = http_error_count + conn_error_count
    failed_count = timeout_count + error_count
    failure_rate_pct = (failed_count / total * 100.0) if total > 0 else 0.0
    throughput_rps = (total / duration_secs) if duration_secs > 0 else 0.0

    return {
        "total_requests": total,
        "ok_count": ok_count,
        "timeout_count": timeout_count,
        "http_error_count": http_error_count,
        "conn_error_count": conn_error_count,
        "error_count": error_count,
        "failed_count": failed_count,
        "failure_rate_pct": round(failure_rate_pct, 3),
        "throughput_rps": round(throughput_rps, 2),
        "latency_ms": summarize_latencies(ok_lats),
        "by_op": by_op,
        "sample_errors": sample_errors,
    }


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
    """Persistent HTTP/1.1 keep-alive client bound to one authenticated identity."""

    def __init__(
        self,
        base_url: str,
        timeout_secs: float = 10.0,
        cookie: Optional[str] = None,
        csrf_token: Optional[str] = None,
        insecure_tls: bool = False,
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
        self.insecure_tls = insecure_tls
        self._conn: Optional[http.client.HTTPConnection] = None
        self.reconnect_count = 0

    def _ensure_conn(self) -> http.client.HTTPConnection:
        if self._conn is None:
            if self.scheme == "https":
                ctx = (
                    ssl._create_unverified_context()
                    if self.insecure_tls
                    else ssl.create_default_context()
                )
                self._conn = http.client.HTTPSConnection(
                    self.host, self.port, timeout=self.timeout_secs, context=ctx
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
        mutate: bool = False,
        extra_headers: Optional[Dict[str, str]] = None,
    ) -> Dict[str, Any]:
        """
        Execute an HTTP request on the persistent connection.
        Returns dict with keys: outcome ('ok'|'timeout'|'conn_error'), status,
        latency_ms, json, text, set_cookie, error.
        """
        method_u = method.upper()
        body_bytes: Optional[bytes] = None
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
            headers["Content-Type"] = "application/json"
            headers["Content-Length"] = str(len(body_bytes))
        elif method_u in ("POST", "PUT", "PATCH"):
            headers["Content-Length"] = "0"
        if extra_headers:
            headers.update(extra_headers)

        # Retry at most once on stale idle keep-alive socket closure before response bytes arrive.
        max_attempts = 2
        for attempt in range(max_attempts):
            t0 = time.monotonic()
            try:
                conn = self._ensure_conn()
                conn.request(method_u, path, body=body_bytes, headers=headers)
                resp = conn.getresponse()
                raw = resp.read()
                elapsed_ms = (time.monotonic() - t0) * 1000.0
                conn_hdr = (resp.getheader("Connection") or "").lower()
                if "close" in conn_hdr:
                    self.close()

                set_cookie = resp.getheader("Set-Cookie")
                parsed_json: Any = None
                text = raw.decode("utf-8", errors="replace")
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
                    "set_cookie": set_cookie,
                    "error": None,
                }
            except (
                http.client.RemoteDisconnected,
                http.client.BadStatusLine,
                BrokenPipeError,
                ConnectionResetError,
            ) as exc:
                self.close()
                self.reconnect_count += 1
                if attempt + 1 < max_attempts:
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
            "error": "exhausted attempts",
        }


def extract_session_cookie(set_cookie_hdr: Optional[str]) -> Optional[str]:
    if not set_cookie_hdr:
        return None
    pair = set_cookie_hdr.split(";", 1)[0].strip()
    return pair if "=" in pair else None


def require_status(
    res: Dict[str, Any], expected: Tuple[int, ...], context: str
) -> Any:
    if res["outcome"] != "ok" or res["status"] not in expected:
        raise RuntimeError(
            f"{context} failed: outcome={res['outcome']} status={res['status']} "
            f"error={res['error']} body={str(res['text'])[:300]}"
        )
    return res["json"]


# =============================================================================
# Mode 1: Seed 100 Members, 100 Projects, 30 Active Identities
# =============================================================================


def run_seed_mode(args: argparse.Namespace) -> int:
    if not args.state_out:
        print("error: --state-out is required for --mode seed", file=sys.stderr)
        return 2
    members_n = int(args.members)
    projects_n = int(args.projects)
    active_n = min(int(args.active), members_n, projects_n)
    recs_per_tbl = int(args.records_per_table)
    timeout_secs = float(args.timeout_ms) / 1000.0
    init_token = (
        args.init_token
        or os.environ.get("NOOKREL_OWNER_INIT_TOKEN")
        or "t155-owner-init-token-001"
    )
    admin_password = args.admin_password or f"NkrAdm#{secrets.token_hex(8)}!"
    member_password = args.member_password or f"NkrMem#{secrets.token_hex(8)}!"

    t0 = time.monotonic()
    admin_client = KeepAliveClient(args.base_url, timeout_secs=timeout_secs)
    try:
        # 1. Bootstrap owner (tolerate 409 ALREADY_INITIALIZED if re-using instance)
        setup_res = admin_client.request(
            "POST",
            "/api/v1/auth/setup",
            body_obj={
                "init_token": init_token,
                "team_name": "Nookrel Perf Baseline Team",
                "admin_username": args.admin_username,
                "admin_password": admin_password,
                "visitor_locale": "zh-CN",
            },
            mutate=True,
        )
        require_status(setup_res, (201, 409), "POST /api/v1/auth/setup")

        # 2. Log in root_admin
        login_res = admin_client.request(
            "POST",
            "/api/v1/auth/login",
            body_obj={
                "identifier": args.admin_username,
                "password": admin_password,
                "visitor_locale": "zh-CN",
            },
            mutate=True,
        )
        login_json = require_status(login_res, (200,), "admin login")
        admin_cookie = extract_session_cookie(login_res["set_cookie"])
        if not admin_cookie:
            raise RuntimeError("admin login did not return Set-Cookie")
        admin_client.cookie = admin_cookie
        admin_client.csrf_token = str(login_json["csrf_token"])
        admin_user_uid = str(login_json["user"]["user_uid"])

        # 3. Create members sequentially (respecting BoundedArgon2Hasher(1, 32))
        members: List[Dict[str, str]] = []
        for idx in range(1, members_n + 1):
            uname = f"perf_member_{idx:03d}"
            u_res = admin_client.request(
                "POST",
                "/api/v1/auth/admin/users",
                body_obj={
                    "username": uname,
                    "password": member_password,
                    "team_role": "member",
                    "locale": "zh-CN" if idx % 2 == 1 else "en",
                },
                mutate=True,
            )
            u_json = require_status(u_res, (201,), f"create user {uname}")
            members.append(
                {
                    "username": uname,
                    "user_uid": str(u_json["user_uid"]),
                }
            )

        # 4. Create projects
        projects: List[Dict[str, str]] = []
        for idx in range(1, projects_n + 1):
            pname = f"T155 Perf Project {idx:03d}"
            p_res = admin_client.request(
                "POST",
                "/api/v1/projects",
                body_obj={
                    "name": pname,
                    "description": f"Baseline performance project #{idx:03d}",
                },
                mutate=True,
            )
            p_json = require_status(p_res, (201,), f"create project {pname}")
            proj = p_json["project"]
            projects.append(
                {
                    "project_uid": str(proj["project_uid"]),
                    "name": pname,
                }
            )

        # 5. Grant active users disjoint exclusive projects + seed passive memberships
        for idx in range(active_n):
            m = members[idx]
            p = projects[idx]
            g_res = admin_client.request(
                "POST",
                f"/api/v1/projects/{p['project_uid']}/members",
                body_obj={
                    "subject_uid": m["user_uid"],
                    "subject_kind": "human",
                    "role": "editor",
                    "granted_actions": "*",
                },
                mutate=True,
            )
            require_status(g_res, (200,), f"grant active member {m['username']} on {p['project_uid']}")

        # Distribute passive members onto non-active projects (or round-robin outside active 0..active_n-1)
        if projects_n > active_n and members_n > active_n:
            passive_projs = projects[active_n:]
            for p_idx, m in enumerate(members[active_n:]):
                target_p = passive_projs[p_idx % len(passive_projs)]
                g_res = admin_client.request(
                    "POST",
                    f"/api/v1/projects/{target_p['project_uid']}/members",
                    body_obj={
                        "subject_uid": m["user_uid"],
                        "subject_kind": "human",
                        "role": "viewer",
                        "granted_actions": "read",
                    },
                    mutate=True,
                )
                require_status(g_res, (200,), f"grant passive member {m['username']}")

        # 6. Seed task, doc, structured table + batch records in each active project
        active_identities: List[Dict[str, Any]] = []
        for idx in range(active_n):
            m = members[idx]
            p = projects[idx]
            puid = p["project_uid"]
            if projects_n > active_n:
                foreign_puid = projects[active_n + (idx % (projects_n - active_n))]["project_uid"]
            elif projects_n >= 2:
                foreign_puid = projects[(idx + 1) % projects_n]["project_uid"]
            else:
                foreign_puid = "prj-nonexistent-foreign-probe"

            # Seed task
            t_res = admin_client.request(
                "POST",
                f"/api/v1/projects/{puid}/tasks",
                body_obj={
                    "title": f"Seed Task {idx + 1:03d}",
                    "description": "Baseline daily operation task",
                    "priority": "medium",
                },
                mutate=True,
            )
            t_json = require_status(t_res, (201,), f"seed task in {puid}")
            task_uid = str(t_json["task_uid"])

            # Seed doc
            d_res = admin_client.request(
                "POST",
                f"/api/v1/projects/{puid}/docs",
                body_obj={
                    "title": f"Seed Doc {idx + 1:03d}",
                    "blocks": [
                        {
                            "block_uid": f"blk-seed-{idx + 1:03d}",
                            "block_type": "paragraph",
                            "content_json": {"text": f"Initial baseline content for user {idx + 1:03d}"},
                        }
                    ],
                },
                mutate=True,
            )
            d_json = require_status(d_res, (201,), f"seed doc in {puid}")
            doc_obj = d_json["document"]
            doc_uid = str(doc_obj["doc_uid"])
            doc_ver = int(doc_obj.get("current_version", 1))

            # Seed structured table + records via single batch call
            tbl_res = admin_client.request(
                "POST",
                f"/api/v1/projects/{puid}/tables",
                body_obj={
                    "name": f"Perf Records {idx + 1:03d}",
                    "fields": [
                        {"name": "Title", "field_type": "text", "is_primary": True},
                        {"name": "Notes", "field_type": "text"},
                    ],
                },
                mutate=True,
            )
            tbl_json = require_status(tbl_res, (201,), f"seed table in {puid}")
            tbl_obj = tbl_json["table"]
            table_uid = str(tbl_obj["table_uid"])
            schema_ver = int(tbl_obj.get("schema_version", 1))
            f_title_uid = str(tbl_obj["fields"][0]["field_uid"])
            f_notes_uid = str(tbl_obj["fields"][1]["field_uid"])

            batch_items = [
                {
                    "op": "create",
                    "values": {
                        f_title_uid: f"Seed Row {r_i + 1:03d} (u{idx + 1:03d})",
                        f_notes_uid: f"Initial baseline note #{r_i + 1:03d}",
                    },
                }
                for r_i in range(max(1, recs_per_tbl))
            ]
            b_res = admin_client.request(
                "POST",
                f"/api/v1/projects/{puid}/tables/{table_uid}/records/batch",
                body_obj={
                    "expected_schema_version": schema_ver,
                    "items": batch_items,
                },
                mutate=True,
            )
            b_json = require_status(b_res, (200,), f"batch seed records in {table_uid}")
            created_recs = b_json["batch"]["created"]
            sample_rec_uid = str(created_recs[0]["record_uid"])
            sample_rec_ver = int(created_recs[0].get("version", 1))

            # Log in this active user sequentially (Argon2id concurrency=1 safe)
            u_client = KeepAliveClient(args.base_url, timeout_secs=timeout_secs)
            try:
                ul_res = u_client.request(
                    "POST",
                    "/api/v1/auth/login",
                    body_obj={
                        "identifier": m["username"],
                        "password": member_password,
                        "visitor_locale": "zh-CN",
                    },
                    mutate=True,
                )
                ul_json = require_status(ul_res, (200,), f"login {m['username']}")
                u_cookie = extract_session_cookie(ul_res["set_cookie"])
                if not u_cookie:
                    raise RuntimeError(f"login {m['username']} missing Set-Cookie")
                u_csrf = str(ul_json["csrf_token"])
            finally:
                u_client.close()

            active_identities.append(
                {
                    "index": idx,
                    "username": m["username"],
                    "user_uid": m["user_uid"],
                    "cookie": u_cookie,
                    "csrf_token": u_csrf,
                    "project_uid": puid,
                    "foreign_project_uid": foreign_puid,
                    "task_uid": task_uid,
                    "doc_uid": doc_uid,
                    "doc_version": doc_ver,
                    "table_uid": table_uid,
                    "schema_version": schema_ver,
                    "field_title_uid": f_title_uid,
                    "field_notes_uid": f_notes_uid,
                    "sample_record_uid": sample_rec_uid,
                    "sample_record_version": sample_rec_ver,
                }
            )

        elapsed_s = round(time.monotonic() - t0, 3)
        state_payload = {
            "schema_version": 1,
            "seeded_at_ms": int(time.time() * 1000),
            "seed_duration_secs": elapsed_s,
            "base_url": args.base_url.rstrip("/"),
            "admin_user_uid": admin_user_uid,
            "members_count": len(members),
            "projects_count": len(projects),
            "active_count": len(active_identities),
            "records_per_table": recs_per_tbl,
            "active_identities": active_identities,
        }
        write_json_atomic(Path(args.state_out), state_payload, private_mode=True)

        summary_out = {
            "ok": True,
            "mode": "seed",
            "seed_duration_secs": elapsed_s,
            "members_count": len(members),
            "projects_count": len(projects),
            "active_count": len(active_identities),
            "records_per_table": recs_per_tbl,
            "state_out": str(args.state_out),
        }
        print(json.dumps(summary_out, indent=2))
        return 0
    finally:
        admin_client.close()


# =============================================================================
# Modes 2/3/4: Daily 1-User, Daily 5-User, Mixed 30-Active Workload Workers
# =============================================================================


class WorkerCollector:
    """Thread-safe collector for workload operations, probes, and created items."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self.reads: List[Dict[str, Any]] = []
        self.writes: List[Dict[str, Any]] = []
        self.auth_probes = {
            "total": 0,
            "denied_ok": 0,
            "auth_bypass_count": 0,
            "error_count": 0,
        }
        self.idempotency_probes = {
            "total": 0,
            "conflict_rejected_ok": 0,
            "duplicate_commit_count": 0,
            "error_count": 0,
        }
        self.created_tasks: List[Dict[str, Any]] = []
        self.created_records: List[Dict[str, Any]] = []
        self.reconnects = 0

    def add_read(self, rec: Dict[str, Any]) -> None:
        with self._lock:
            self.reads.append(rec)

    def add_write(self, rec: Dict[str, Any]) -> None:
        with self._lock:
            self.writes.append(rec)

    def record_auth_probe(self, status: Optional[int], outcome: str) -> None:
        with self._lock:
            self.auth_probes["total"] += 1
            if outcome == "ok" and status in (403, 404):
                self.auth_probes["denied_ok"] += 1
            elif outcome == "ok" and status is not None and 200 <= status < 300:
                self.auth_probes["auth_bypass_count"] += 1
            else:
                self.auth_probes["error_count"] += 1

    def record_idempotency_probe(self, status: Optional[int], outcome: str) -> None:
        with self._lock:
            self.idempotency_probes["total"] += 1
            if outcome == "ok" and status == 409:
                self.idempotency_probes["conflict_rejected_ok"] += 1
            elif outcome == "ok" and status is not None and 200 <= status < 300:
                self.idempotency_probes["duplicate_commit_count"] += 1
            else:
                self.idempotency_probes["error_count"] += 1

    def add_created_task(self, item: Dict[str, Any]) -> None:
        with self._lock:
            self.created_tasks.append(item)

    def add_created_record(self, item: Dict[str, Any]) -> None:
        with self._lock:
            self.created_records.append(item)

    def add_reconnects(self, n: int) -> None:
        with self._lock:
            self.reconnects += n


def classify_response(
    op: str, res: Dict[str, Any], expected_statuses: Tuple[int, ...]
) -> Dict[str, Any]:
    if res["outcome"] != "ok":
        return {
            "op": op,
            "outcome": res["outcome"],
            "status": res["status"],
            "latency_ms": res["latency_ms"],
            "error": res["error"],
        }
    if res["status"] not in expected_statuses:
        return {
            "op": op,
            "outcome": "http_error",
            "status": res["status"],
            "latency_ms": res["latency_ms"],
            "error": f"expected {expected_statuses}, got {res['status']}: {str(res['text'])[:180]}",
        }
    return {
        "op": op,
        "outcome": "ok",
        "status": res["status"],
        "latency_ms": res["latency_ms"],
        "error": None,
    }


def _ensure_doc_lease(
    client: KeepAliveClient,
    doc_uid: str,
    lease_token: Optional[str],
    lease_acquired_mono: float,
    renew_after_secs: float = 55.0,
) -> Tuple[Optional[str], float, Optional[Dict[str, Any]]]:
    now_m = time.monotonic()
    if lease_token and (now_m - lease_acquired_mono) < renew_after_secs:
        return (lease_token, lease_acquired_mono, None)
    if lease_token:
        renew_res = client.request(
            "POST",
            f"/api/v1/docs/{doc_uid}/lease/renew",
            body_obj={"lease_token": lease_token, "ttl_ms": 120000},
            mutate=True,
        )
        if renew_res["outcome"] == "ok" and renew_res["status"] == 200:
            return (lease_token, time.monotonic(), None)
        # Lease expired or was released/taken over; fall back to fresh acquire.
    res = client.request(
        "POST",
        f"/api/v1/docs/{doc_uid}/lease/acquire",
        body_obj={"ttl_ms": 120000},
        mutate=True,
    )
    if res["outcome"] == "ok" and res["status"] == 200 and isinstance(res["json"], dict):
        tok = res["json"].get("lease", {}).get("lease_token")
        if tok:
            return (str(tok), time.monotonic(), None)
    return (None, 0.0, res)


def _save_doc_step(
    client: KeepAliveClient,
    identity: Dict[str, Any],
    doc_ver: int,
    lease_token: Optional[str],
    lease_mono: float,
    step_num: int,
) -> Tuple[Dict[str, Any], int, Optional[str], float]:
    doc_uid = identity["doc_uid"]
    lease_token, lease_mono, lease_err = _ensure_doc_lease(
        client, doc_uid, lease_token, lease_mono
    )
    if lease_err is not None or not lease_token:
        return (
            classify_response(
                "doc_save_lease",
                lease_err
                or {
                    "outcome": "conn_error",
                    "status": None,
                    "latency_ms": 0.0,
                    "text": "",
                    "error": "missing lease token",
                },
                (200,),
            ),
            doc_ver,
            None,
            0.0,
        )

    def _do_save(ver: int, tok: str) -> Dict[str, Any]:
        return client.request(
            "POST",
            f"/api/v1/docs/{doc_uid}/save",
            body_obj={
                "lease_token": tok,
                "expected_version": ver,
                "title": f"Doc {identity['index'] + 1:03d} rev {step_num}",
                "blocks": [
                    {
                        "block_uid": f"blk-seed-{identity['index'] + 1:03d}",
                        "block_type": "paragraph",
                        "content_json": {
                            "text": f"Updated doc body u{identity['index'] + 1:03d} step {step_num}"
                        },
                    }
                ],
                "save_kind": "manual",
            },
            mutate=True,
        )

    res = _do_save(doc_ver, lease_token)
    # If version drifted (e.g., resuming from existing state file), refresh once and retry
    if res["outcome"] == "ok" and res["status"] == 409 and isinstance(res["json"], dict):
        cur_v = res["json"].get("current_version")
        if isinstance(cur_v, int):
            doc_ver = cur_v
            res = _do_save(doc_ver, lease_token)
    # If lease expired (423), re-acquire once and retry
    elif res["outcome"] == "ok" and res["status"] == 423:
        lease_token, lease_mono, lease_err2 = _ensure_doc_lease(client, doc_uid, None, 0.0)
        if lease_err2 is None and lease_token:
            res = _do_save(doc_ver, lease_token)

    rec = classify_response("doc_save", res, (200,))
    if rec["outcome"] == "ok" and isinstance(res["json"], dict):
        new_v = res["json"].get("receipt", {}).get("version_no")
        if isinstance(new_v, int):
            doc_ver = new_v
        else:
            doc_ver += 1
    return (rec, doc_ver, lease_token, lease_mono)


def _paginate_records_step(
    client: KeepAliveClient, identity: Dict[str, Any]
) -> List[Dict[str, Any]]:
    puid = identity["project_uid"]
    tuid = identity["table_uid"]
    out: List[Dict[str, Any]] = []
    res1 = client.request(
        "GET", f"/api/v1/projects/{puid}/tables/{tuid}/records?limit=10"
    )
    out.append(classify_response("records_page_1", res1, (200,)))
    if res1["outcome"] == "ok" and res1["status"] == 200 and isinstance(res1["json"], dict):
        nxt = res1["json"].get("next_cursor")
        if nxt:
            q_cur = urllib.parse.quote(str(nxt), safe="")
            res2 = client.request(
                "GET",
                f"/api/v1/projects/{puid}/tables/{tuid}/records?limit=10&cursor={q_cur}",
            )
            out.append(classify_response("records_page_2", res2, (200,)))
    return out


def _sync_live_versions(
    client: KeepAliveClient, identity: Dict[str, Any]
) -> Tuple[int, int]:
    """Fetch live doc current_version and sample record version before starting loop."""
    doc_ver = int(identity.get("doc_version", 1))
    rec_ver = int(identity.get("sample_record_version", 1))

    d_res = client.request("GET", f"/api/v1/docs/{identity['doc_uid']}")
    if d_res["outcome"] == "ok" and d_res["status"] == 200 and isinstance(d_res["json"], dict):
        d_obj = d_res["json"].get("document", d_res["json"])
        if isinstance(d_obj, dict) and isinstance(d_obj.get("current_version"), int):
            doc_ver = int(d_obj["current_version"])

    r_res = client.request(
        "GET",
        f"/api/v1/projects/{identity['project_uid']}/tables/{identity['table_uid']}/records/{identity['sample_record_uid']}",
    )
    if r_res["outcome"] == "ok" and r_res["status"] == 200 and isinstance(r_res["json"], dict):
        r_obj = r_res["json"].get("record", r_res["json"])
        if isinstance(r_obj, dict) and isinstance(r_obj.get("version"), int):
            rec_ver = int(r_obj["version"])

    return (doc_ver, rec_ver)


def run_daily_worker(
    base_url: str,
    identity: Dict[str, Any],
    end_mono: float,
    think_secs: float,
    timeout_secs: float,
    stop_event: threading.Event,
    collector: WorkerCollector,
    worker_slot: int,
    total_workers: int,
) -> None:
    client = KeepAliveClient(
        base_url,
        timeout_secs=timeout_secs,
        cookie=identity["cookie"],
        csrf_token=identity["csrf_token"],
    )
    lease_token: Optional[str] = None
    lease_mono = 0.0
    try:
        # Stagger worker start evenly across one think interval
        if total_workers > 1 and think_secs > 0:
            stagger = min(think_secs, 3.0) * (worker_slot / max(1, total_workers))
            if stop_event.wait(timeout=stagger):
                return

        doc_ver, _ = _sync_live_versions(client, identity)
        puid = identity["project_uid"]
        tuid = identity["task_uid"]
        step = 0

        while not stop_event.is_set() and time.monotonic() < end_mono:
            step += 1
            op_idx = (step - 1) % 4
            if op_idx == 0:
                res_list = client.request("GET", "/api/v1/projects")
                collector.add_read(classify_response("projects_list", res_list, (200,)))
                if not stop_event.is_set() and time.monotonic() < end_mono:
                    res_home = client.request("GET", f"/api/v1/projects/{puid}/home")
                    collector.add_read(classify_response("project_home", res_home, (200,)))
            elif op_idx == 1:
                res_tu = client.request(
                    "POST",
                    f"/api/v1/projects/{puid}/tasks/{tuid}",
                    body_obj={
                        "title": f"Daily Task u{identity['index'] + 1:03d} #{step}",
                        "description": f"Daily progress update #{step}",
                    },
                    mutate=True,
                )
                collector.add_write(classify_response("task_update", res_tu, (200,)))
            elif op_idx == 2:
                rec, doc_ver, lease_token, lease_mono = _save_doc_step(
                    client, identity, doc_ver, lease_token, lease_mono, step
                )
                collector.add_write(rec)
            else:
                for rec in _paginate_records_step(client, identity):
                    collector.add_read(rec)

            if think_secs > 0 and time.monotonic() < end_mono:
                remaining = end_mono - time.monotonic()
                if remaining > 0:
                    stop_event.wait(timeout=min(think_secs, remaining))
    finally:
        if lease_token:
            try:
                client.request(
                    "POST",
                    f"/api/v1/docs/{identity['doc_uid']}/lease/release",
                    body_obj={"lease_token": lease_token},
                    mutate=True,
                )
            except Exception:
                pass
        collector.add_reconnects(client.reconnect_count)
        client.close()


def run_mixed_30a_worker(
    base_url: str,
    identity: Dict[str, Any],
    end_mono: float,
    think_secs: float,
    timeout_secs: float,
    stop_event: threading.Event,
    collector: WorkerCollector,
    worker_slot: int,
    total_workers: int,
) -> None:
    rng = random.Random(155000 + int(identity["index"]))
    client = KeepAliveClient(
        base_url,
        timeout_secs=timeout_secs,
        cookie=identity["cookie"],
        csrf_token=identity["csrf_token"],
    )
    lease_token: Optional[str] = None
    lease_mono = 0.0
    try:
        # Spread 30 workers evenly so we never create an artificial t=0 stampede
        if total_workers > 1 and think_secs > 0:
            stagger = min(think_secs, 8.0) * (worker_slot / max(1, total_workers))
            if stop_event.wait(timeout=stagger):
                return

        doc_ver, sample_rec_ver = _sync_live_versions(client, identity)
        puid = identity["project_uid"]
        foreign_puid = identity["foreign_project_uid"]
        tuid = identity["task_uid"]
        tbl_uid = identity["table_uid"]
        f_title = identity["field_title_uid"]
        f_notes = identity["field_notes_uid"]
        sample_rec_uid = identity["sample_record_uid"]

        step = 0
        while not stop_event.is_set() and time.monotonic() < end_mono:
            step += 1
            # 75% reads (mod 4 in {0, 1, 2}), 25% writes (mod 4 == 3)
            slot = step % 4
            if slot == 0:
                res = client.request("GET", f"/api/v1/projects/{puid}/home")
                collector.add_read(classify_response("project_home", res, (200,)))
            elif slot == 1:
                if (step // 4) % 2 == 0:
                    res = client.request("GET", f"/api/v1/projects/{puid}/tasks/workspace")
                    collector.add_read(classify_response("tasks_workspace", res, (200,)))
                else:
                    res = client.request("GET", f"/api/v1/docs/{identity['doc_uid']}")
                    collector.add_read(classify_response("doc_get", res, (200,)))
            elif slot == 2:
                for rec in _paginate_records_step(client, identity):
                    collector.add_read(rec)
            else:
                w_kind = (step // 4) % 5
                if w_kind == 0:
                    title = f"MixedTask u{identity['index'] + 1:03d} s{step}"
                    res = client.request(
                        "POST",
                        f"/api/v1/projects/{puid}/tasks",
                        body_obj={
                            "title": title,
                            "description": f"Created by active identity {identity['username']}",
                            "priority": "medium",
                        },
                        mutate=True,
                    )
                    rec = classify_response("task_create", res, (201,))
                    collector.add_write(rec)
                    if rec["outcome"] == "ok" and isinstance(res["json"], dict):
                        new_tuid = res["json"].get("task_uid")
                        if new_tuid:
                            collector.add_created_task(
                                {
                                    "identity_index": identity["index"],
                                    "project_uid": puid,
                                    "task_uid": str(new_tuid),
                                    "expected_title": title,
                                }
                            )
                elif w_kind == 1:
                    res = client.request(
                        "POST",
                        f"/api/v1/projects/{puid}/tasks/{tuid}",
                        body_obj={
                            "title": f"Seed Task u{identity['index'] + 1:03d} upd {step}",
                            "description": f"Updated at step {step}",
                        },
                        mutate=True,
                    )
                    collector.add_write(classify_response("task_update", res, (200,)))
                elif w_kind == 2:
                    row_title = f"MixedRec u{identity['index'] + 1:03d} s{step}"
                    res = client.request(
                        "POST",
                        f"/api/v1/projects/{puid}/tables/{tbl_uid}/records",
                        body_obj={
                            "values": {
                                f_title: row_title,
                                f_notes: f"step={step}",
                            }
                        },
                        mutate=True,
                    )
                    rec = classify_response("record_create", res, (201,))
                    collector.add_write(rec)
                    if rec["outcome"] == "ok" and isinstance(res["json"], dict):
                        new_ruid = res["json"].get("record", {}).get("record_uid")
                        if new_ruid:
                            collector.add_created_record(
                                {
                                    "identity_index": identity["index"],
                                    "project_uid": puid,
                                    "table_uid": tbl_uid,
                                    "record_uid": str(new_ruid),
                                    "field_title_uid": f_title,
                                    "expected_title": row_title,
                                }
                            )
                elif w_kind == 3:
                    res = client.request(
                        "PATCH",
                        f"/api/v1/projects/{puid}/tables/{tbl_uid}/records/{sample_rec_uid}",
                        body_obj={
                            "values": {
                                f_title: f"Updated Row u{identity['index'] + 1:03d} s{step}",
                                f_notes: f"ver={sample_rec_ver}",
                            },
                            "expected_version": sample_rec_ver,
                        },
                        mutate=True,
                    )
                    rec = classify_response("record_update", res, (200,))
                    collector.add_write(rec)
                    if rec["outcome"] == "ok" and isinstance(res["json"], dict):
                        nxt_v = res["json"].get("record", {}).get("version")
                        sample_rec_ver = int(nxt_v) if isinstance(nxt_v, int) else sample_rec_ver + 1
                else:
                    rec, doc_ver, lease_token, lease_mono = _save_doc_step(
                        client, identity, doc_ver, lease_token, lease_mono, step
                    )
                    collector.add_write(rec)

            # Periodic unauthorized cross-project probe (MUST return 403/404, zero auth bypass)
            if step % 15 == 0 and not stop_event.is_set() and time.monotonic() < end_mono:
                probe_res = client.request("GET", f"/api/v1/projects/{foreign_puid}")
                collector.record_auth_probe(probe_res["status"], probe_res["outcome"])
                if not stop_event.is_set() and time.monotonic() < end_mono:
                    probe_w = client.request(
                        "POST",
                        f"/api/v1/projects/{foreign_puid}/tasks",
                        body_obj={"title": "Unauthorized Probe"},
                        mutate=True,
                    )
                    collector.record_auth_probe(probe_w["status"], probe_w["outcome"])

            # Periodic stale-version duplicate-submission probe (MUST return 409 CONFLICT)
            if step % 20 == 0 and not stop_event.is_set() and time.monotonic() < end_mono:
                stale_ver = max(1, sample_rec_ver - 1)
                if sample_rec_ver == 1:
                    # Advance version once cleanly so stale_ver=1 is genuinely stale
                    adv = client.request(
                        "PATCH",
                        f"/api/v1/projects/{puid}/tables/{tbl_uid}/records/{sample_rec_uid}",
                        body_obj={
                            "values": {f_notes: f"idemp-prep-{step}"},
                            "expected_version": sample_rec_ver,
                        },
                        mutate=True,
                    )
                    if adv["outcome"] == "ok" and adv["status"] == 200 and isinstance(adv["json"], dict):
                        nxt_v = adv["json"].get("record", {}).get("version")
                        sample_rec_ver = int(nxt_v) if isinstance(nxt_v, int) else sample_rec_ver + 1
                        stale_ver = sample_rec_ver - 1
                if sample_rec_ver > stale_ver:
                    dup_res = client.request(
                        "PATCH",
                        f"/api/v1/projects/{puid}/tables/{tbl_uid}/records/{sample_rec_uid}",
                        body_obj={
                            "values": {f_notes: f"duplicate-stale-{step}"},
                            "expected_version": stale_ver,
                        },
                        mutate=True,
                    )
                    collector.record_idempotency_probe(dup_res["status"], dup_res["outcome"])

            if think_secs > 0 and time.monotonic() < end_mono:
                jittered = think_secs * rng.uniform(0.8, 1.2)
                remaining = end_mono - time.monotonic()
                if remaining > 0:
                    stop_event.wait(timeout=min(jittered, remaining))
    finally:
        if lease_token:
            try:
                client.request(
                    "POST",
                    f"/api/v1/docs/{identity['doc_uid']}/lease/release",
                    body_obj={"lease_token": lease_token},
                    mutate=True,
                )
            except Exception:
                pass
        collector.add_reconnects(client.reconnect_count)
        client.close()


def run_readback_audit(
    base_url: str,
    identities: List[Dict[str, Any]],
    collector: WorkerCollector,
    timeout_secs: float,
    max_checks_per_kind: int = 80,
) -> Dict[str, Any]:
    """Read back acknowledged created tasks & records to verify 0 data loss / 0 duplicate UIDs."""
    id_by_idx = {int(i["index"]): i for i in identities}

    tasks = collector.created_tasks
    records = collector.created_records

    task_uids = [t["task_uid"] for t in tasks]
    rec_uids = [r["record_uid"] for r in records]
    dup_uids = (len(task_uids) - len(set(task_uids))) + (len(rec_uids) - len(set(rec_uids)))

    # Uniform deterministic stride sample up to max_checks_per_kind
    def _sample(items: List[Dict[str, Any]], cap: int) -> List[Dict[str, Any]]:
        if len(items) <= cap:
            return items
        stride = max(1, len(items) // cap)
        return items[::stride][:cap]

    tasks_to_check = _sample(tasks, max_checks_per_kind)
    recs_to_check = _sample(records, max_checks_per_kind)

    checked = 0
    missing = 0
    mismatch = 0

    clients: Dict[int, KeepAliveClient] = {}
    try:
        def _get_client(idx: int) -> KeepAliveClient:
            if idx not in clients:
                ident = id_by_idx[idx]
                clients[idx] = KeepAliveClient(
                    base_url,
                    timeout_secs=timeout_secs,
                    cookie=ident["cookie"],
                    csrf_token=ident["csrf_token"],
                )
            return clients[idx]

        for t in tasks_to_check:
            checked += 1
            c = _get_client(int(t["identity_index"]))
            res = c.request(
                "GET", f"/api/v1/projects/{t['project_uid']}/tasks/{t['task_uid']}"
            )
            if res["outcome"] != "ok" or res["status"] != 200 or not isinstance(res["json"], dict):
                missing += 1
            elif res["json"].get("title") != t["expected_title"]:
                mismatch += 1

        for r in recs_to_check:
            checked += 1
            c = _get_client(int(r["identity_index"]))
            res = c.request(
                "GET",
                f"/api/v1/projects/{r['project_uid']}/tables/{r['table_uid']}/records/{r['record_uid']}",
            )
            if res["outcome"] != "ok" or res["status"] != 200 or not isinstance(res["json"], dict):
                missing += 1
            else:
                rec_obj = res["json"].get("record", res["json"])
                vals = rec_obj.get("values", {}) if isinstance(rec_obj, dict) else {}
                if vals.get(r["field_title_uid"]) != r["expected_title"]:
                    mismatch += 1
    finally:
        for c in clients.values():
            c.close()

    return {
        "created_tasks_total": len(tasks),
        "created_records_total": len(records),
        "checked_count": checked,
        "missing_count": missing,
        "mismatch_count": mismatch,
        "data_loss_count": missing + mismatch,
        "duplicate_uid_count": dup_uids,
        "duplicate_commit_count": dup_uids + int(collector.idempotency_probes["duplicate_commit_count"]),
    }


def run_workload_mode(args: argparse.Namespace) -> int:
    if not args.state:
        print("error: --state is required for workload modes", file=sys.stderr)
        return 2
    state = json.loads(Path(args.state).read_text(encoding="utf-8"))
    identities: List[Dict[str, Any]] = list(state["active_identities"])
    base_url = (args.base_url or state.get("base_url") or "").rstrip("/")
    if not base_url:
        print("error: --base-url is required", file=sys.stderr)
        return 2

    mode = args.mode
    if mode == "daily-1u":
        selected = identities[:1]
        default_think = 1500
    elif mode == "daily-5u":
        selected = identities[:5]
        default_think = 2500
    elif mode == "mixed-30a":
        selected = identities[:30]
        default_think = 15000
    else:
        print(f"error: unsupported mode {mode}", file=sys.stderr)
        return 2

    if not selected:
        print("error: state file has 0 active_identities", file=sys.stderr)
        return 2

    duration_secs = max(1.0, float(args.duration_secs))
    think_ms = int(args.think_ms) if args.think_ms is not None else default_think
    think_secs = max(0.0, think_ms / 1000.0)
    timeout_secs = float(args.timeout_ms) / 1000.0
    min_samples = int(args.min_samples)

    stop_event = threading.Event()

    def _handle_sig(_signum: int, _frame: Any) -> None:
        stop_event.set()

    signal.signal(signal.SIGTERM, _handle_sig)
    signal.signal(signal.SIGINT, _handle_sig)

    collector = WorkerCollector()
    started_at_ms = int(time.time() * 1000)
    start_mono = time.monotonic()
    end_mono = start_mono + duration_secs

    target_fn = run_mixed_30a_worker if mode == "mixed-30a" else run_daily_worker
    threads: List[threading.Thread] = []
    for slot, ident in enumerate(selected):
        th = threading.Thread(
            target=target_fn,
            args=(
                base_url,
                ident,
                end_mono,
                think_secs,
                timeout_secs,
                stop_event,
                collector,
                slot,
                len(selected),
            ),
            daemon=True,
        )
        threads.append(th)
        th.start()

    for th in threads:
        th.join()

    actual_duration = max(0.001, time.monotonic() - start_mono)
    ended_at_ms = int(time.time() * 1000)

    readback = (
        run_readback_audit(base_url, selected, collector, timeout_secs=timeout_secs)
        if mode == "mixed-30a"
        else {
            "created_tasks_total": 0,
            "created_records_total": 0,
            "checked_count": 0,
            "missing_count": 0,
            "mismatch_count": 0,
            "data_loss_count": 0,
            "duplicate_uid_count": 0,
            "duplicate_commit_count": 0,
        }
    )

    reads_summary = summarize_op_records(collector.reads, actual_duration)
    writes_summary = summarize_op_records(collector.writes, actual_duration)
    combined_summary = summarize_op_records(
        collector.reads + collector.writes, actual_duration
    )

    samples_ok = reads_summary["ok_count"] >= min_samples and (
        mode != "mixed-30a" or writes_summary["ok_count"] >= min_samples
    )
    zero_failures = combined_summary["failure_rate_pct"] == 0.0
    zero_auth_bypass = (
        collector.auth_probes["auth_bypass_count"] == 0
        and collector.auth_probes["error_count"] == 0
    )
    zero_idemp_err = (
        collector.idempotency_probes["duplicate_commit_count"] == 0
        and collector.idempotency_probes["error_count"] == 0
    )
    zero_data_loss = (
        readback["data_loss_count"] == 0 and readback["duplicate_commit_count"] == 0
    )

    ok = samples_ok and zero_failures and zero_auth_bypass and zero_idemp_err and zero_data_loss
    report: Dict[str, Any] = {
        "schema_version": 1,
        "mode": mode,
        "base_url": base_url,
        "started_at_ms": started_at_ms,
        "ended_at_ms": ended_at_ms,
        "configured_duration_secs": duration_secs,
        "duration_secs": round(actual_duration, 3),
        "think_ms": think_ms,
        "min_samples": min_samples,
        "members_count": state.get("members_count"),
        "projects_count": state.get("projects_count"),
        "active_users": len(selected),
        "keep_alive_reconnects": collector.reconnects,
        "ok": ok,
        "checks": {
            "samples_ok": samples_ok,
            "zero_failures": zero_failures,
            "zero_auth_bypass": zero_auth_bypass,
            "zero_idempotency_errors": zero_idemp_err,
            "zero_data_loss": zero_data_loss,
        },
        "reads": reads_summary,
        "writes": writes_summary,
        "combined": combined_summary,
        "auth_probes": collector.auth_probes,
        "idempotency_probes": collector.idempotency_probes,
        "readback_audit": readback,
    }

    if args.out:
        write_json_atomic(Path(args.out), report)
    else:
        print(json.dumps(report, indent=2))
    return 0 if ok else 1


def build_arg_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        description="Nookrel T155 multi-identity baseline workload driver."
    )
    p.add_argument(
        "--mode",
        choices=["seed", "daily-1u", "daily-5u", "mixed-30a"],
        required=True,
        help="Execution mode",
    )
    p.add_argument("--base-url", type=str, default=None, help="Nookrel base URL (http://host:port)")
    p.add_argument("--init-token", type=str, default=None, help="NOOKREL_OWNER_INIT_TOKEN for setup")
    p.add_argument("--admin-username", type=str, default="t155owner", help="Bootstrap admin username")
    p.add_argument("--admin-password", type=str, default=None, help="Bootstrap admin password (ephemeral if omitted)")
    p.add_argument("--member-password", type=str, default=None, help="Synthetic member password (ephemeral if omitted)")
    p.add_argument("--members", type=int, default=100, help="Total members to seed (default: 100)")
    p.add_argument("--projects", type=int, default=100, help="Total projects to seed (default: 100)")
    p.add_argument("--active", type=int, default=30, help="Active logged-in identities to seed (default: 30)")
    p.add_argument("--records-per-table", type=int, default=25, help="Initial table rows per active project")
    p.add_argument("--state-out", type=str, default=None, help="Output path for seeded state JSON")

    p.add_argument("--state", type=str, default=None, help="Path to seeded state JSON")
    p.add_argument("--duration-secs", type=float, default=1800.0, help="Workload duration in seconds")
    p.add_argument("--think-ms", type=int, default=None, help="Per-user think time in milliseconds")
    p.add_argument("--timeout-ms", type=int, default=10000, help="Per-request socket timeout in milliseconds")
    p.add_argument("--min-samples", type=int, default=100, help="Minimum required samples per category")
    p.add_argument("--out", type=str, default=None, help="Output JSON report path")
    return p


def main(argv: Optional[List[str]] = None) -> int:
    parser = build_arg_parser()
    args = parser.parse_args(argv)
    if args.mode == "seed":
        return run_seed_mode(args)
    return run_workload_mode(args)


if __name__ == "__main__":
    sys.exit(main())
