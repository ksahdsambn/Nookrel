#!/usr/bin/env python3
"""
Unit & loopback end-to-end mock-server tests for tools/perf/nk-t155-workload.py.

Runs on both Linux and Windows with Python 3 stdlib only:
    PYTHONDONTWRITEBYTECODE=1 python3 -m unittest -v tools/perf/test_nk_t155_workload.py
"""

from __future__ import annotations

import importlib.util
import json
import tempfile
import threading
import unittest
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

PERF_DIR = Path(__file__).resolve().parent


def load_workload_module() -> Any:
    spec = importlib.util.spec_from_file_location(
        "nk_t155_workload", PERF_DIR / "nk-t155-workload.py"
    )
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


wl = load_workload_module()


class MockNookrelState:
    def __init__(
        self,
        *,
        inject_auth_bypass: bool = False,
        inject_data_loss: bool = False,
        inject_dup_commit: bool = False,
    ) -> None:
        self.lock = threading.Lock()
        self.initialized = False
        self.inject_auth_bypass = inject_auth_bypass
        self.inject_data_loss = inject_data_loss
        self.inject_dup_commit = inject_dup_commit
        self.seq = 0
        self.users: Dict[str, Dict[str, Any]] = {}
        self.sessions: Dict[str, Dict[str, Any]] = {}
        self.projects: Dict[str, Dict[str, Any]] = {}
        self.memberships: Dict[str, Dict[str, str]] = {}
        self.tasks: Dict[str, Dict[str, Any]] = {}
        self.docs: Dict[str, Dict[str, Any]] = {}
        self.doc_leases: Dict[str, str] = {}
        self.lease_acquire_calls = 0
        self.lease_renew_calls = 0
        self.tables: Dict[str, Dict[str, Any]] = {}
        self.records: Dict[str, List[Dict[str, Any]]] = {}

    def next_id(self, prefix: str) -> str:
        self.seq += 1
        return f"{prefix}-{self.seq:05d}"


def make_mock_server(state: MockNookrelState) -> Tuple[ThreadingHTTPServer, int]:
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, format: str, *args: Any) -> None:
            return

        def _read_json(self) -> Any:
            cl = int(self.headers.get("Content-Length") or "0")
            raw = self.rfile.read(cl) if cl > 0 else b""
            return json.loads(raw.decode("utf-8")) if raw else {}

        def _send(
            self,
            status: int,
            payload: Any,
            extra_headers: Optional[Dict[str, str]] = None,
        ) -> None:
            body = json.dumps(payload).encode("utf-8")
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Connection", "keep-alive")
            if extra_headers:
                for k, v in extra_headers.items():
                    self.send_header(k, v)
            self.end_headers()
            self.wfile.write(body)

        def _auth(self, require_csrf: bool) -> Optional[Dict[str, Any]]:
            ck = self.headers.get("Cookie") or ""
            tok = ""
            for part in ck.split(";"):
                p = part.strip()
                if p.startswith("nookrel_session="):
                    tok = p.split("=", 1)[1]
            sess = state.sessions.get(tok)
            if not sess:
                self._send(401, {"code": "UNAUTHENTICATED"})
                return None
            if require_csrf:
                if self.headers.get("X-CSRF-Token") != sess["csrf_token"] or not self.headers.get("Origin"):
                    self._send(403, {"code": "CSRF_INVALID"})
                    return None
            return sess

        def _can_access(self, sess: Dict[str, Any], puid: str) -> bool:
            if sess["role"] == "root_admin":
                return True
            if state.inject_auth_bypass:
                return True
            return sess["user_uid"] in state.memberships.get(puid, {})

        def do_GET(self) -> None:
            parsed = urllib.parse.urlparse(self.path)
            path = parsed.path
            qs = urllib.parse.parse_qs(parsed.query)
            with state.lock:
                sess = self._auth(False)
                if not sess:
                    return
                if path == "/api/v1/projects":
                    visible = [
                        p for puid, p in state.projects.items() if self._can_access(sess, puid)
                    ]
                    self._send(200, {"projects": visible})
                    return
                parts = [p for p in path.split("/") if p]
                # /api/v1/projects/{puid}
                if len(parts) == 4 and parts[:3] == ["api", "v1", "projects"]:
                    puid = parts[3]
                    if puid not in state.projects or not self._can_access(sess, puid):
                        self._send(403, {"code": "FORBIDDEN"})
                        return
                    self._send(200, {"project": state.projects[puid]})
                    return
                # /api/v1/projects/{puid}/home
                if len(parts) == 5 and parts[:3] == ["api", "v1", "projects"] and parts[4] == "home":
                    puid = parts[3]
                    if not self._can_access(sess, puid):
                        self._send(403, {"code": "FORBIDDEN"})
                        return
                    self._send(200, {"modules": [], "version": 1, "collapsed_ids": []})
                    return
                # /api/v1/projects/{puid}/tasks/workspace
                if len(parts) == 6 and parts[:3] == ["api", "v1", "projects"] and parts[4:] == ["tasks", "workspace"]:
                    puid = parts[3]
                    if not self._can_access(sess, puid):
                        self._send(403, {"code": "FORBIDDEN"})
                        return
                    items = [t for t in state.tasks.values() if t["project_uid"] == puid]
                    self._send(200, {"tasks": items})
                    return
                # /api/v1/projects/{puid}/tasks/{tuid}
                if len(parts) == 6 and parts[:3] == ["api", "v1", "projects"] and parts[4] == "tasks":
                    puid, tuid = parts[3], parts[5]
                    if not self._can_access(sess, puid):
                        self._send(403, {"code": "FORBIDDEN"})
                        return
                    task = state.tasks.get(tuid)
                    if not task or state.inject_data_loss:
                        self._send(404, {"code": "NOT_FOUND"})
                        return
                    self._send(200, task)
                    return
                # /api/v1/docs/{duid}
                if len(parts) == 4 and parts[:3] == ["api", "v1", "docs"]:
                    duid = parts[3]
                    doc = state.docs.get(duid)
                    if not doc or not self._can_access(sess, doc["project_uid"]):
                        self._send(403, {"code": "FORBIDDEN"})
                        return
                    self._send(200, {"ok": True, "document": doc})
                    return
                # /api/v1/projects/{puid}/tables/{tuid}/records
                if len(parts) == 7 and parts[:3] == ["api", "v1", "projects"] and parts[4] == "tables" and parts[6] == "records":
                    puid, tbl_uid = parts[3], parts[5]
                    if not self._can_access(sess, puid):
                        self._send(403, {"code": "FORBIDDEN"})
                        return
                    limit = int(qs.get("limit", ["10"])[0])
                    cursor = int(qs.get("cursor", ["0"])[0])
                    all_recs = state.records.get(tbl_uid, [])
                    chunk = all_recs[cursor : cursor + limit]
                    nxt = str(cursor + limit) if cursor + limit < len(all_recs) else None
                    self._send(200, {"records": chunk, "next_cursor": nxt})
                    return
                # /api/v1/projects/{puid}/tables/{tuid}/records/{ruid}
                if len(parts) == 8 and parts[:3] == ["api", "v1", "projects"] and parts[4] == "tables" and parts[6] == "records":
                    puid, tbl_uid, ruid = parts[3], parts[5], parts[7]
                    if not self._can_access(sess, puid):
                        self._send(403, {"code": "FORBIDDEN"})
                        return
                    found = next((r for r in state.records.get(tbl_uid, []) if r["record_uid"] == ruid), None)
                    if not found or state.inject_data_loss:
                        self._send(404, {"code": "NOT_FOUND"})
                        return
                    self._send(200, {"record": found})
                    return
                self._send(404, {"code": "NOT_FOUND"})

        def do_POST(self) -> None:
            parsed = urllib.parse.urlparse(self.path)
            path = parsed.path
            body = self._read_json()
            with state.lock:
                if path == "/api/v1/auth/setup":
                    if state.initialized:
                        self._send(409, {"code": "ALREADY_INITIALIZED"})
                        return
                    state.initialized = True
                    uid = state.next_id("usr")
                    uname = body["admin_username"]
                    state.users[uname] = {"user_uid": uid, "username": uname, "role": "root_admin"}
                    self._send(201, {"admin_user_uid": uid, "admin_username": uname})
                    return
                if path == "/api/v1/auth/login":
                    uname = body["identifier"]
                    u = state.users.get(uname)
                    if not u:
                        self._send(401, {"code": "INVALID_CREDENTIALS"})
                        return
                    tok = state.next_id("sess")
                    csrf = state.next_id("csrf")
                    state.sessions[tok] = {
                        "user_uid": u["user_uid"],
                        "username": uname,
                        "role": u["role"],
                        "csrf_token": csrf,
                    }
                    self._send(
                        200,
                        {"session_uid": tok, "csrf_token": csrf, "user": u},
                        extra_headers={"Set-Cookie": f"nookrel_session={tok}; Path=/; HttpOnly"},
                    )
                    return

                sess = self._auth(True)
                if not sess:
                    return
                if path == "/api/v1/auth/admin/users":
                    uid = state.next_id("usr")
                    uname = body["username"]
                    state.users[uname] = {"user_uid": uid, "username": uname, "role": "member"}
                    self._send(201, {"user_uid": uid, "username": uname})
                    return
                if path == "/api/v1/projects":
                    puid = state.next_id("prj")
                    proj = {"project_uid": puid, "name": body["name"]}
                    state.projects[puid] = proj
                    state.memberships[puid] = {sess["user_uid"]: "project_admin"}
                    self._send(201, {"project": proj})
                    return

                parts = [p for p in path.split("/") if p]
                # /api/v1/projects/{puid}/members
                if len(parts) == 5 and parts[:3] == ["api", "v1", "projects"] and parts[4] == "members":
                    puid = parts[3]
                    state.memberships.setdefault(puid, {})[body["subject_uid"]] = body["role"]
                    self._send(200, {"ok": True})
                    return
                # /api/v1/projects/{puid}/tasks
                if len(parts) == 5 and parts[:3] == ["api", "v1", "projects"] and parts[4] == "tasks":
                    puid = parts[3]
                    if not self._can_access(sess, puid):
                        self._send(403, {"code": "FORBIDDEN"})
                        return
                    tuid = state.next_id("tsk")
                    task = {"task_uid": tuid, "project_uid": puid, "title": body["title"], "version": 1}
                    state.tasks[tuid] = task
                    self._send(201, task)
                    return
                # /api/v1/projects/{puid}/tasks/{tuid}
                if len(parts) == 6 and parts[:3] == ["api", "v1", "projects"] and parts[4] == "tasks":
                    puid, tuid = parts[3], parts[5]
                    if not self._can_access(sess, puid):
                        self._send(403, {"code": "FORBIDDEN"})
                        return
                    task = state.tasks[tuid]
                    task["title"] = body.get("title", task["title"])
                    task["version"] += 1
                    self._send(200, task)
                    return
                # /api/v1/projects/{puid}/docs
                if len(parts) == 5 and parts[:3] == ["api", "v1", "projects"] and parts[4] == "docs":
                    puid = parts[3]
                    duid = state.next_id("doc")
                    doc = {"doc_uid": duid, "project_uid": puid, "title": body["title"], "current_version": 1}
                    state.docs[duid] = doc
                    self._send(201, {"ok": True, "document": doc})
                    return
                # /api/v1/docs/{duid}/lease/acquire
                if len(parts) == 6 and parts[:3] == ["api", "v1", "docs"] and parts[4:] == ["lease", "acquire"]:
                    duid = parts[3]
                    state.lease_acquire_calls += 1
                    if duid in state.doc_leases:
                        self._send(423, {"ok": False, "code": "ALREADY_LOCKED"})
                        return
                    tok = state.next_id("lease")
                    state.doc_leases[duid] = tok
                    self._send(200, {"ok": True, "lease": {"lease_token": tok}})
                    return
                # /api/v1/docs/{duid}/lease/renew
                if len(parts) == 6 and parts[:3] == ["api", "v1", "docs"] and parts[4:] == ["lease", "renew"]:
                    duid = parts[3]
                    state.lease_renew_calls += 1
                    active_tok = state.doc_leases.get(duid)
                    if not active_tok or body.get("lease_token") != active_tok:
                        self._send(423, {"ok": False, "code": "LEASE_INVALID_OR_EXPIRED"})
                        return
                    self._send(200, {"ok": True, "expires_at_ms": 9999999999999})
                    return
                # /api/v1/docs/{duid}/lease/release
                if len(parts) == 6 and parts[:3] == ["api", "v1", "docs"] and parts[4:] == ["lease", "release"]:
                    duid = parts[3]
                    if state.doc_leases.get(duid) == body.get("lease_token"):
                        state.doc_leases.pop(duid, None)
                    self._send(200, {"ok": True})
                    return
                # /api/v1/docs/{duid}/save
                if len(parts) == 5 and parts[:3] == ["api", "v1", "docs"] and parts[4] == "save":
                    duid = parts[3]
                    doc = state.docs[duid]
                    if body["expected_version"] != doc["current_version"]:
                        self._send(409, {"code": "VERSION_CONFLICT", "current_version": doc["current_version"]})
                        return
                    doc["current_version"] += 1
                    self._send(200, {"ok": True, "receipt": {"version_no": doc["current_version"]}})
                    return
                # /api/v1/projects/{puid}/tables
                if len(parts) == 5 and parts[:3] == ["api", "v1", "projects"] and parts[4] == "tables":
                    puid = parts[3]
                    tbl_uid = state.next_id("tbl")
                    fields = [
                        {"field_uid": state.next_id("fld"), "name": f["name"]}
                        for f in body.get("fields", [])
                    ]
                    tbl = {"table_uid": tbl_uid, "project_uid": puid, "schema_version": 1, "fields": fields}
                    state.tables[tbl_uid] = tbl
                    state.records[tbl_uid] = []
                    self._send(201, {"table": tbl})
                    return
                # /api/v1/projects/{puid}/tables/{tuid}/records/batch
                if len(parts) == 8 and parts[:3] == ["api", "v1", "projects"] and parts[4] == "tables" and parts[6:] == ["records", "batch"]:
                    tbl_uid = parts[5]
                    created = []
                    for item in body.get("items", []):
                        rec = {"record_uid": state.next_id("rec"), "version": 1, "values": item.get("values", {})}
                        state.records.setdefault(tbl_uid, []).append(rec)
                        created.append(rec)
                    self._send(200, {"batch": {"created": created}})
                    return
                # /api/v1/projects/{puid}/tables/{tuid}/records
                if len(parts) == 7 and parts[:3] == ["api", "v1", "projects"] and parts[4] == "tables" and parts[6] == "records":
                    puid, tbl_uid = parts[3], parts[5]
                    if not self._can_access(sess, puid):
                        self._send(403, {"code": "FORBIDDEN"})
                        return
                    rec = {"record_uid": state.next_id("rec"), "version": 1, "values": body.get("values", {})}
                    state.records.setdefault(tbl_uid, []).append(rec)
                    self._send(201, {"record": rec})
                    return
                self._send(404, {"code": "NOT_FOUND"})

        def do_PATCH(self) -> None:
            parsed = urllib.parse.urlparse(self.path)
            parts = [p for p in parsed.path.split("/") if p]
            body = self._read_json()
            with state.lock:
                sess = self._auth(True)
                if not sess:
                    return
                if len(parts) == 8 and parts[:3] == ["api", "v1", "projects"] and parts[4] == "tables" and parts[6] == "records":
                    puid, tbl_uid, ruid = parts[3], parts[5], parts[7]
                    if not self._can_access(sess, puid):
                        self._send(403, {"code": "FORBIDDEN"})
                        return
                    rec = next((r for r in state.records.get(tbl_uid, []) if r["record_uid"] == ruid), None)
                    if not rec:
                        self._send(404, {"code": "NOT_FOUND"})
                        return
                    exp_v = body.get("expected_version")
                    if exp_v is not None and exp_v != rec["version"] and not state.inject_dup_commit:
                        self._send(409, {"code": "VERSION_CONFLICT", "current_version": rec["version"]})
                        return
                    rec["values"].update(body.get("values", {}))
                    rec["version"] += 1
                    self._send(200, {"record": rec})
                    return
                self._send(404, {"code": "NOT_FOUND"})

    srv = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    srv.daemon_threads = True
    return (srv, srv.server_address[1])


class TestT155WorkloadDriver(unittest.TestCase):
    def test_seed_daily_1u_daily_5u_and_mixed_30a_end_to_end(self) -> None:
        state = MockNookrelState()
        srv, port = make_mock_server(state)
        th = threading.Thread(target=srv.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True)
        th.start()
        try:
            base = f"http://127.0.0.1:{port}"
            with tempfile.TemporaryDirectory() as tmpdir:
                tmp = Path(tmpdir)
                state_file = tmp / "state.json"

                rc_seed = wl.main(
                    [
                        "--mode",
                        "seed",
                        "--base-url",
                        base,
                        "--init-token",
                        "test-init-tok",
                        "--members",
                        "12",
                        "--projects",
                        "12",
                        "--active",
                        "6",
                        "--records-per-table",
                        "15",
                        "--state-out",
                        str(state_file),
                    ]
                )
                self.assertEqual(rc_seed, 0)
                st_data = json.loads(state_file.read_text(encoding="utf-8"))
                self.assertEqual(st_data["members_count"], 12)
                self.assertEqual(st_data["projects_count"], 12)
                self.assertEqual(st_data["active_count"], 6)
                self.assertEqual(len(st_data["active_identities"]), 6)

                out_1u = tmp / "1u.json"
                rc_1u = wl.main(
                    [
                        "--mode",
                        "daily-1u",
                        "--base-url",
                        base,
                        "--state",
                        str(state_file),
                        "--duration-secs",
                        "1.2",
                        "--think-ms",
                        "5",
                        "--min-samples",
                        "5",
                        "--out",
                        str(out_1u),
                    ]
                )
                self.assertEqual(rc_1u, 0)
                d1 = json.loads(out_1u.read_text(encoding="utf-8"))
                self.assertTrue(d1["ok"])
                self.assertEqual(d1["active_users"], 1)
                self.assertGreaterEqual(d1["reads"]["ok_count"], 5)
                self.assertGreaterEqual(d1["writes"]["ok_count"], 1)

                out_5u = tmp / "5u.json"
                rc_5u = wl.main(
                    [
                        "--mode",
                        "daily-5u",
                        "--base-url",
                        base,
                        "--state",
                        str(state_file),
                        "--duration-secs",
                        "1.2",
                        "--think-ms",
                        "5",
                        "--min-samples",
                        "10",
                        "--out",
                        str(out_5u),
                    ]
                )
                self.assertEqual(rc_5u, 0)
                d5 = json.loads(out_5u.read_text(encoding="utf-8"))
                self.assertTrue(d5["ok"])
                self.assertEqual(d5["active_users"], 5)

                out_30a = tmp / "30a.json"
                rc_30a = wl.main(
                    [
                        "--mode",
                        "mixed-30a",
                        "--base-url",
                        base,
                        "--state",
                        str(state_file),
                        "--duration-secs",
                        "1.5",
                        "--think-ms",
                        "5",
                        "--min-samples",
                        "10",
                        "--out",
                        str(out_30a),
                    ]
                )
                self.assertEqual(rc_30a, 0)
                d30 = json.loads(out_30a.read_text(encoding="utf-8"))
                self.assertTrue(d30["ok"])
                self.assertEqual(d30["auth_probes"]["auth_bypass_count"], 0)
                self.assertGreater(d30["auth_probes"]["denied_ok"], 0)
                self.assertEqual(d30["idempotency_probes"]["duplicate_commit_count"], 0)
                self.assertGreater(d30["idempotency_probes"]["conflict_rejected_ok"], 0)
                self.assertEqual(d30["readback_audit"]["data_loss_count"], 0)
                self.assertGreater(d30["readback_audit"]["checked_count"], 0)
        finally:
            srv.shutdown()
            srv.server_close()
            th.join(timeout=2.0)

    def test_detects_auth_bypass_and_data_loss_and_duplicate_commit(self) -> None:
        for fault_name, kwargs, check_fn in [
            (
                "auth_bypass",
                {"inject_auth_bypass": True},
                lambda r: r["auth_probes"]["auth_bypass_count"] > 0,
            ),
            (
                "data_loss",
                {"inject_data_loss": True},
                lambda r: r["readback_audit"]["data_loss_count"] > 0,
            ),
            (
                "dup_commit",
                {"inject_dup_commit": True},
                lambda r: r["idempotency_probes"]["duplicate_commit_count"] > 0,
            ),
        ]:
            with self.subTest(fault=fault_name):
                state = MockNookrelState(**kwargs)
                srv, port = make_mock_server(state)
                th = threading.Thread(
                    target=srv.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True
                )
                th.start()
                try:
                    base = f"http://127.0.0.1:{port}"
                    with tempfile.TemporaryDirectory() as tmpdir:
                        tmp = Path(tmpdir)
                        st = tmp / "st.json"
                        out = tmp / "out.json"
                        self.assertEqual(
                            wl.main(
                                [
                                    "--mode",
                                    "seed",
                                    "--base-url",
                                    base,
                                    "--members",
                                    "4",
                                    "--projects",
                                    "4",
                                    "--active",
                                    "2",
                                    "--records-per-table",
                                    "5",
                                    "--state-out",
                                    str(st),
                                ]
                            ),
                            0,
                        )
                        rc = wl.main(
                            [
                                "--mode",
                                "mixed-30a",
                                "--base-url",
                                base,
                                "--state",
                                str(st),
                                "--duration-secs",
                                "1.2",
                                "--think-ms",
                                "2",
                                "--min-samples",
                                "5",
                                "--out",
                                str(out),
                            ]
                        )
                        rep = json.loads(out.read_text(encoding="utf-8"))
                        self.assertEqual(rc, 1)
                        self.assertFalse(rep["ok"])
                        self.assertTrue(check_fn(rep), f"expected fault detection for {fault_name}: {rep}")
                finally:
                    srv.shutdown()
                    srv.server_close()
                    th.join(timeout=2.0)

    def test_doc_lease_renew_and_expired_fallback(self) -> None:
        state = MockNookrelState()
        srv, port = make_mock_server(state)
        th = threading.Thread(
            target=srv.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True
        )
        th.start()
        try:
            base = f"http://127.0.0.1:{port}"
            with tempfile.TemporaryDirectory() as tmpdir:
                st_path = Path(tmpdir) / "st.json"
                self.assertEqual(
                    wl.main(
                        [
                            "--mode",
                            "seed",
                            "--base-url",
                            base,
                            "--members",
                            "2",
                            "--projects",
                            "2",
                            "--active",
                            "1",
                            "--records-per-table",
                            "2",
                            "--state-out",
                            str(st_path),
                        ]
                    ),
                    0,
                )
                ident = json.loads(st_path.read_text(encoding="utf-8"))["active_identities"][0]
                doc_uid = ident["doc_uid"]
                client = wl.KeepAliveClient(
                    base,
                    timeout_secs=5.0,
                    cookie=ident["cookie"],
                    csrf_token=ident["csrf_token"],
                )
                try:
                    # 1. Initial acquire -> 200
                    tok1, mono1, err1 = wl._ensure_doc_lease(client, doc_uid, None, 0.0, renew_after_secs=0.0)
                    self.assertIsNone(err1)
                    self.assertIsNotNone(tok1)
                    self.assertEqual(state.lease_acquire_calls, 1)
                    self.assertEqual(state.lease_renew_calls, 0)

                    # 2. Past renew window while lease is STILL active -> MUST call lease/renew (200), NOT 423!
                    tok2, mono2, err2 = wl._ensure_doc_lease(
                        client, doc_uid, tok1, mono1 - 60.0, renew_after_secs=55.0
                    )
                    self.assertIsNone(err2)
                    self.assertEqual(tok2, tok1)
                    self.assertEqual(state.lease_acquire_calls, 1)
                    self.assertEqual(state.lease_renew_calls, 1)

                    # 3. Simulate server lease expiry -> renew returns 423 -> seamlessly falls back to acquire (200)!
                    with state.lock:
                        state.doc_leases.pop(doc_uid, None)
                    tok3, _mono3, err3 = wl._ensure_doc_lease(
                        client, doc_uid, tok2, mono2 - 60.0, renew_after_secs=55.0
                    )
                    self.assertIsNone(err3)
                    self.assertIsNotNone(tok3)
                    self.assertNotEqual(tok3, tok1)
                    self.assertEqual(state.lease_acquire_calls, 2)
                    self.assertEqual(state.lease_renew_calls, 2)
                finally:
                    client.close()
        finally:
            srv.shutdown()
            srv.server_close()
            th.join(timeout=2.0)


if __name__ == "__main__":
    unittest.main()
