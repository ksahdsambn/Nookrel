#!/usr/bin/env python3
"""
Unit, SQLite bulk-seed & loopback HTTP tests for tools/perf/nk-t156-seed-and-bench.py.

Runs on both Linux and Windows with Python 3 stdlib only:
    PYTHONDONTWRITEBYTECODE=1 python3 -m unittest -v tools/perf/test_nk_t156.py
"""

from __future__ import annotations

import importlib.util
import json
import sqlite3
import tempfile
import threading
import unittest
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

PERF_DIR = Path(__file__).resolve().parent


def load_t156_module() -> Any:
    spec = importlib.util.spec_from_file_location(
        "nk_t156_seed_and_bench", PERF_DIR / "nk-t156-seed-and-bench.py"
    )
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


t156 = load_t156_module()


class TestT156TokenizeAndBulkSeedSqlite(unittest.TestCase):
    def test_tokenize_for_index_cjk_bigrams_and_ascii(self) -> None:
        toks = t156.tokenize_for_index("Apollo 量产核验 Test_1")
        parts = toks.split()
        self.assertIn("apollo", parts)
        self.assertIn("test_1", parts)
        self.assertIn("量产", parts)
        self.assertIn("产核", parts)
        self.assertIn("核验", parts)
        self.assertIn("量", parts)

    def test_bulk_seed_sqlite_exact_counts_and_fts5_match(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            tmp = Path(tmpdir)
            db_path = tmp / "nookrel.db"
            state_path = tmp / "state.json"
            out_path = tmp / "seed_out.json"

            conn = sqlite3.connect(db_path)
            conn.executescript(
                """
                CREATE TABLE projects (id INTEGER PRIMARY KEY AUTOINCREMENT, project_uid TEXT UNIQUE, name TEXT);
                CREATE TABLE tbl_tables (id INTEGER PRIMARY KEY AUTOINCREMENT, table_uid TEXT UNIQUE, project_id INTEGER, name TEXT);
                CREATE TABLE tbl_fields (
                    id INTEGER PRIMARY KEY AUTOINCREMENT, field_uid TEXT UNIQUE, table_id INTEGER,
                    name TEXT, field_type TEXT, is_indexed INTEGER DEFAULT 0, is_unique INTEGER DEFAULT 0,
                    deleted_at_ms INTEGER
                );
                CREATE TABLE tbl_records (
                    id INTEGER PRIMARY KEY AUTOINCREMENT, record_uid TEXT UNIQUE, table_id INTEGER,
                    version INTEGER, position INTEGER, values_json TEXT,
                    created_by_uid TEXT, updated_by_uid TEXT, created_at_ms INTEGER, updated_at_ms INTEGER,
                    deleted_at_ms INTEGER
                );
                CREATE TABLE tbl_typed_indexes (
                    id INTEGER PRIMARY KEY AUTOINCREMENT, table_id INTEGER, field_id INTEGER,
                    record_id INTEGER, text_val TEXT, num_val REAL, int_val INTEGER
                );
                CREATE TABLE tasks (
                    id INTEGER PRIMARY KEY AUTOINCREMENT, task_uid TEXT UNIQUE, project_id INTEGER,
                    title TEXT, description TEXT, created_by_uid TEXT, updated_by_uid TEXT,
                    created_at_ms INTEGER, updated_at_ms INTEGER, deleted_at_ms INTEGER
                );
                CREATE TABLE doc_documents (
                    id INTEGER PRIMARY KEY AUTOINCREMENT, doc_uid TEXT UNIQUE, project_id INTEGER,
                    title TEXT, current_version INTEGER, plain_text TEXT,
                    created_by_uid TEXT, updated_by_uid TEXT, created_at_ms INTEGER, updated_at_ms INTEGER,
                    deleted_at_ms INTEGER
                );
                CREATE TABLE search_index_meta (
                    id INTEGER PRIMARY KEY, index_version INTEGER, last_rebuilt_at_ms INTEGER,
                    last_sync_at_ms INTEGER, embedding_enabled INTEGER
                );
                INSERT INTO search_index_meta VALUES (1, 1, 0, 0, 0);
                CREATE TABLE search_index_items (
                    id INTEGER PRIMARY KEY AUTOINCREMENT, item_key TEXT UNIQUE, resource_type TEXT,
                    resource_uid TEXT, parent_uid TEXT, project_id INTEGER, project_uid TEXT,
                    content_version INTEGER, location_anchor TEXT, title_raw TEXT, body_raw TEXT,
                    title_tokens TEXT, body_tokens TEXT, author_uid TEXT, updated_at_ms INTEGER,
                    index_version INTEGER, indexed_at_ms INTEGER
                );
                CREATE VIRTUAL TABLE search_fts USING fts5(
                    title_tokens, body_tokens, content='search_index_items', content_rowid='id',
                    tokenize='unicode61 remove_diacritics 0'
                );
                CREATE TRIGGER trg_ai AFTER INSERT ON search_index_items BEGIN
                    INSERT INTO search_fts(rowid, title_tokens, body_tokens)
                    VALUES (new.id, new.title_tokens, new.body_tokens);
                END;
                INSERT INTO projects (project_uid, name) VALUES ('prj-156', 'Scale');
                INSERT INTO tbl_tables (table_uid, project_id, name) VALUES ('tbl-156', 1, 'Scale100kTable');
                """
            )
            fields = []
            specs = [
                ("Title", "text", 1),
                ("Status", "text", 1),
                ("Region", "text", 1),
                ("PriorityScore", "integer", 1),
                ("Amount", "decimal", 1),
            ] + [(f"Col{i:02d}", "text", 0) for i in range(6, 51)]
            for idx, (fname, ftype, is_idx) in enumerate(specs, start=1):
                fuid = f"fld-{idx:02d}"
                conn.execute(
                    "INSERT INTO tbl_fields (field_uid, table_id, name, field_type, is_indexed) VALUES (?, 1, ?, ?, ?)",
                    (fuid, fname, ftype, is_idx),
                )
                fields.append(
                    {
                        "field_uid": fuid,
                        "name": fname,
                        "field_type": ftype,
                        "is_primary": idx == 1,
                        "is_indexed": bool(is_idx),
                    }
                )
            conn.commit()
            conn.close()

            state_path.write_text(
                json.dumps(
                    {
                        "project_uid": "prj-156",
                        "table_uid": "tbl-156",
                        "owner_user_uid": "usr-owner",
                        "fields": fields,
                        "indexed_fields": fields[:5],
                    }
                ),
                encoding="utf-8",
            )

            rc = t156.main(
                [
                    "--mode",
                    "bulk-seed-sqlite",
                    "--db-path",
                    str(db_path),
                    "--state",
                    str(state_path),
                    "--rows",
                    "400",
                    "--search-objects",
                    "400",
                    "--out",
                    str(out_path),
                ]
            )
            self.assertEqual(rc, 0)
            rep = json.loads(out_path.read_text(encoding="utf-8"))
            self.assertTrue(rep["ok"])
            self.assertEqual(rep["rows_total"], 400)
            self.assertEqual(rep["fields_count"], 50)
            self.assertEqual(rep["indexed_fields_count"], 5)
            self.assertEqual(rep["typed_index_rows_total"], 2000)
            self.assertEqual(rep["search_objects_total"], 400)
            self.assertEqual(rep["fts_rows_total"], 400)

            # Verify live FTS5 MATCH works on both English and CJK bigram queries!
            conn2 = sqlite3.connect(db_path)
            en_hits = conn2.execute(
                "SELECT COUNT(1) FROM search_fts WHERE search_fts MATCH 'apollo'"
            ).fetchone()[0]
            zh_hits = conn2.execute(
                "SELECT COUNT(1) FROM search_fts WHERE search_fts MATCH '量产 产核 核验'"
            ).fetchone()[0]
            conn2.close()
            self.assertGreater(en_hits, 0)
            self.assertGreater(zh_hits, 0)


class MockT156ServerState:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.seq = 0
        self.users: Dict[str, Dict[str, Any]] = {}
        self.sessions: Dict[str, Dict[str, Any]] = {}
        self.members: Dict[str, set] = {}
        self.fields: List[Dict[str, Any]] = []
        self.record_count = 1000
        self.uploads: Dict[str, bytes] = {}
        self.import_sessions: Dict[str, Dict[str, Any]] = {}
        self.search_docs: List[str] = ["apollo 量产核验", "zephyr 基准搜索", "horizon 并发测试", "cobalt 数据归档", "meridian 索引检索"]

    def nid(self, prefix: str) -> str:
        self.seq += 1
        return f"{prefix}-{self.seq:05d}"


def make_mock_t156_server(st: MockT156ServerState) -> Tuple[ThreadingHTTPServer, int]:
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, format: str, *args: Any) -> None:
            return

        def _read_body(self) -> bytes:
            cl = int(self.headers.get("Content-Length") or "0")
            return self.rfile.read(cl) if cl > 0 else b""

        def _send(self, code: int, obj: Any, extra: Optional[Dict[str, str]] = None) -> None:
            raw = json.dumps(obj).encode("utf-8")
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(raw)))
            self.send_header("Connection", "keep-alive")
            if extra:
                for k, v in extra.items():
                    self.send_header(k, v)
            self.end_headers()
            self.wfile.write(raw)

        def _auth(self) -> Optional[Dict[str, Any]]:
            ck = self.headers.get("Cookie") or ""
            tok = ""
            for p in ck.split(";"):
                if p.strip().startswith("nookrel_session="):
                    tok = p.strip().split("=", 1)[1]
            s = st.sessions.get(tok)
            if not s:
                self._send(401, {"code": "UNAUTHENTICATED"})
                return None
            return s

        def do_GET(self) -> None:
            parsed = urllib.parse.urlparse(self.path)
            qs = urllib.parse.parse_qs(parsed.query)
            with st.lock:
                sess = self._auth()
                if not sess:
                    return
                if parsed.path.endswith("/stats"):
                    self._send(200, {"stats": {"record_rows": st.record_count}})
                    return
                if parsed.path.endswith("/records"):
                    lim = int(qs.get("limit", ["50"])[0])
                    recs = [{"record_uid": f"rec-{i}", "version": 1, "values": {}} for i in range(lim)]
                    self._send(200, {"records": recs, "has_more": True, "next_cursor": "c_50"})
                    return
                if parsed.path == "/api/v1/search":
                    q = qs.get("q", [""])[0]
                    puid = qs.get("project_uid", ["prj-1"])[0]
                    if sess["role"] != "root_admin" and sess["user_uid"] not in st.members.get(puid, set()):
                        self._send(200, {"query": q, "total": 0, "hits": []})
                        return
                    hits = [{"resource_uid": f"hit-{i}", "title": d} for i, d in enumerate(st.search_docs) if q.lower() in d.lower()]
                    self._send(200, {"query": q, "total": len(hits), "hits": hits})
                    return
                self._send(404, {"code": "NOT_FOUND"})

        def do_PUT(self) -> None:
            raw = self._read_body()
            parsed = urllib.parse.urlparse(self.path)
            with st.lock:
                if not self._auth():
                    return
                if "/chunks/" in parsed.path:
                    suid = parsed.path.split("/uploads/")[1].split("/chunks/")[0]
                    st.uploads[suid] = raw
                    self._send(200, {"ok": True})
                    return
                if parsed.path.endswith("/mapping"):
                    self._send(200, {"session": {"status": "mapped"}, "inspection": {}})
                    return
                self._send(404, {"code": "NOT_FOUND"})

        def do_DELETE(self) -> None:
            _ = self._read_body()
            with st.lock:
                if not self._auth():
                    return
                if "/records/" in self.path:
                    st.record_count = max(0, st.record_count - 1)
                    self._send(200, {"ok": True})
                    return
                self._send(404, {"code": "NOT_FOUND"})

        def do_POST(self) -> None:
            raw = self._read_body()
            body = json.loads(raw.decode("utf-8")) if raw else {}
            parsed = urllib.parse.urlparse(self.path)
            path = parsed.path
            with st.lock:
                if path == "/api/v1/auth/setup":
                    uid = st.nid("usr")
                    st.users[body["admin_username"]] = {"user_uid": uid, "role": "root_admin"}
                    self._send(201, {"admin_user_uid": uid})
                    return
                if path == "/api/v1/auth/login":
                    u = st.users[body["identifier"]]
                    tok = st.nid("sess")
                    csrf = st.nid("csrf")
                    st.sessions[tok] = {"user_uid": u["user_uid"], "role": u["role"], "csrf": csrf}
                    self._send(
                        200,
                        {"session_uid": tok, "csrf_token": csrf, "user": u},
                        extra={"Set-Cookie": f"nookrel_session={tok}; Path=/; HttpOnly"},
                    )
                    return
                sess = self._auth()
                if not sess:
                    return
                if path == "/api/v1/auth/admin/users":
                    uid = st.nid("usr")
                    st.users[body["username"]] = {"user_uid": uid, "role": "member"}
                    self._send(201, {"user_uid": uid})
                    return
                if path == "/api/v1/projects":
                    puid = st.nid("prj")
                    st.members[puid] = {sess["user_uid"]}
                    self._send(201, {"project": {"project_uid": puid}})
                    return
                if path.endswith("/members"):
                    puid = path.split("/projects/")[1].split("/")[0]
                    st.members.setdefault(puid, set()).add(body["subject_uid"])
                    self._send(200, {"ok": True})
                    return
                if path.endswith("/members/remove"):
                    puid = path.split("/projects/")[1].split("/")[0]
                    st.members.setdefault(puid, set()).discard(body["subject_uid"])
                    self._send(200, {"ok": True})
                    return
                if path.endswith("/tables"):
                    tuid = st.nid("tbl")
                    st.fields = [
                        {
                            "field_uid": st.nid("fld"),
                            "name": f["name"],
                            "field_type": f["field_type"],
                            "is_primary": bool(f.get("is_primary")),
                            "is_indexed": bool(f.get("is_indexed")),
                        }
                        for f in body["fields"]
                    ]
                    self._send(201, {"table": {"table_uid": tuid, "schema_version": 1, "fields": st.fields}})
                    return
                if path.endswith("/records/query"):
                    self._send(200, {"total_matched": 500, "records": [{"record_uid": "rec-1", "version": 1, "values": {}}]})
                    return
                if path.endswith("/records"):
                    st.record_count += 1
                    st.search_docs.append(json.dumps(body.get("values", {})))
                    self._send(201, {"record": {"record_uid": st.nid("rec"), "version": 1}})
                    return
                if path.endswith("/docs"):
                    st.search_docs.append(body.get("title", ""))
                    self._send(201, {"ok": True, "document": {"doc_uid": st.nid("doc"), "current_version": 1}})
                    return
                if path.endswith("/uploads"):
                    self._send(201, {"session_uid": st.nid("up")})
                    return
                if path.endswith("/complete"):
                    self._send(200, {"file_uid": st.nid("fil"), "version_uid": st.nid("fver")})
                    return
                if path.endswith("/import-sessions"):
                    if body.get("source_format") not in ("csv", "xlsx", "workbook_range"):
                        self._send(400, {"code": "INVALID_INPUT", "message": "invalid source_format"})
                        return
                    sid = st.nid("imp")
                    st.import_sessions[sid] = {"created": 0}
                    self._send(201, {"session_uid": sid, "status": "draft"})
                    return
                if path.endswith("/inspect"):
                    self._send(200, {"regions": [{"sheet_name": "CSV", "total_data_rows": 1000}]})
                    return
                if path.endswith("/plan"):
                    self._send(200, {"plan": {"total_summary": {"create_count": 1000, "error_count": 0}}})
                    return
                if path.endswith("/cancel"):
                    self._send(200, {"status": "cancelled"})
                    return
                if path.endswith("/publish"):
                    sid = path.split("/import-sessions/")[1].split("/")[0]
                    st.record_count += 1000
                    st.import_sessions[sid]["created"] = 1000
                    self._send(200, {"report": {"created_count": 1000, "failed_count": 0}})
                    return
                if path.endswith("/rollback"):
                    sid = path.split("/import-sessions/")[1].split("/")[0]
                    n = st.import_sessions[sid]["created"]
                    st.record_count -= n
                    self._send(200, {"rollback": {"reverted_count": n, "conflict_count": 0}})
                    return
                self._send(404, {"code": "NOT_FOUND"})

    srv = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    srv.daemon_threads = True
    return (srv, srv.server_address[1])


class TestT156EndToEndMock(unittest.TestCase):
    def test_setup_schema_and_bench_api(self) -> None:
        st = MockT156ServerState()
        srv, port = make_mock_t156_server(st)
        th = threading.Thread(target=srv.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True)
        th.start()
        try:
            base = f"http://127.0.0.1:{port}"
            with tempfile.TemporaryDirectory() as tmpdir:
                tmp = Path(tmpdir)
                st_path = tmp / "state.json"
                out_path = tmp / "bench.json"

                rc1 = t156.main(
                    [
                        "--mode",
                        "setup-schema",
                        "--base-url",
                        base,
                        "--init-token",
                        "tok-156",
                        "--state-out",
                        str(st_path),
                    ]
                )
                self.assertEqual(rc1, 0)
                sd = json.loads(st_path.read_text(encoding="utf-8"))
                self.assertEqual(len(sd["fields"]), 50)
                self.assertEqual(len(sd["indexed_fields"]), 5)

                rc2 = t156.main(
                    [
                        "--mode",
                        "bench-api",
                        "--base-url",
                        base,
                        "--state",
                        str(st_path),
                        "--min-samples",
                        "15",
                        "--out",
                        str(out_path),
                    ]
                )
                self.assertEqual(rc2, 0)
                rep = json.loads(out_path.read_text(encoding="utf-8"))
                self.assertTrue(rep["ok"])
                self.assertEqual(rep["table_first_screen"]["ok_count"], 15)
                self.assertEqual(rep["indexed_filter_sort"]["ok_count"], 15)
                self.assertEqual(rep["indexed_filter_sort"]["indexed_columns_tested"], 5)
                self.assertTrue(rep["paste_10k_cells"]["ok"])
                self.assertEqual(rep["paste_10k_cells"]["total_cells"], 10000)
                self.assertEqual(rep["paste_10k_cells"]["rows_after_rollback"], 1000)
                self.assertEqual(rep["fts5_search_100k"]["ok_count"], 15)
                self.assertTrue(rep["update_searchable"]["ok"])
                self.assertTrue(rep["revocation_denial"]["ok"])
                self.assertEqual(rep["revocation_denial"]["post_revoke_hits"], 0)
        finally:
            srv.shutdown()
            srv.server_close()
            th.join(timeout=2.0)


if __name__ == "__main__":
    unittest.main()
