#!/usr/bin/env python3
"""
Nookrel Performance Load Generator, RTT Probe & Calibration Server (T154+, PRD §14.2).

Zero external dependencies (Python 3 stdlib only). Supports 4 modes:
1. `--serve-calibration-probe`: ThreadingHTTPServer with `/fast`, `/health`,
   `/timeout?delay_ms=...`, `/model-call?wait_ms=...`,
   `POST /alloc-peak?mb=...&hold_secs=...`, and `POST /cpu-peak?secs=...`.
2. `--mode calibration`: Drives known memory/CPU spikes + >=100 normal requests +
   deliberate timeout batch + external model-wait separation batch, strictly counting
   every timeout/error in failure_rate_pct and separating model_wait_ms from app_only_ms.
3. `--mode http-bench`: Generic concurrent HTTP percentile benchmark enforcing
   `--min-samples` (default 100), strict timeout-as-failure accounting, and optional
   `X-Nookrel-Model-Wait-Ms` separation.
4. `--mode rtt`: Measures >=100 real TCP connect (+ optional HTTP GET) RTT samples.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import gc
import http.client
import json
import math
import os
import signal
import socket
import ssl
import sys
import threading
import time
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple


def percentile(values: List[float], pct: float) -> Optional[float]:
    """Linear-interpolated percentile (pct in [0, 100])."""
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


def compute_app_only_ms(total_ms: float, model_wait_ms: float) -> float:
    """Separate external model wait time from application processing latency."""
    return max(0.0, float(total_ms) - max(0.0, float(model_wait_ms)))


def aggregate_request_outcomes(
    outcomes: List[Dict[str, Any]],
    duration_secs: float,
) -> Dict[str, Any]:
    """
    Aggregate per-request outcomes into percentile & failure-rate statistics.
    Strictly includes ALL timeouts, connection errors, and HTTP status mismatches
    in the denominator and failure_rate_pct (never silently dropped).
    """
    total = len(outcomes)
    ok_latencies: List[float] = []
    all_latencies: List[float] = []
    model_waits: List[float] = []
    app_only_latencies: List[float] = []
    status_codes: Dict[str, int] = {}

    ok_count = 0
    timeout_count = 0
    conn_error_count = 0
    http_error_count = 0

    for item in outcomes:
        lat = float(item["latency_ms"])
        all_latencies.append(lat)
        st = item.get("status")
        if st is not None:
            key = str(st)
            status_codes[key] = status_codes.get(key, 0) + 1

        kind = item["outcome"]
        if kind == "ok":
            ok_count += 1
            ok_latencies.append(lat)
            mw = float(item.get("model_wait_ms") or 0.0)
            model_waits.append(mw)
            app_only_latencies.append(compute_app_only_ms(lat, mw))
        elif kind == "timeout":
            timeout_count += 1
        elif kind == "http_error":
            http_error_count += 1
        else:
            conn_error_count += 1

    error_count = conn_error_count + http_error_count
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
        "duration_secs": round(duration_secs, 3),
        "throughput_rps": round(throughput_rps, 2),
        "status_codes": status_codes,
        "latency_ms": summarize_latencies(ok_latencies),
        "all_attempts_latency_ms": summarize_latencies(all_latencies),
        "model_wait_ms": summarize_latencies(model_waits),
        "app_only_ms": summarize_latencies(app_only_latencies),
    }


def write_json_atomic(path: Path, payload: Dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = path.with_name(f"{path.name}.tmp.{os.getpid()}")
    tmp_path.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    os.replace(tmp_path, path)


# =============================================================================
# Mode 1: Calibration Probe Server (runs on EC-22 Native or Container)
# =============================================================================


class ReusableThreadingHTTPServer(ThreadingHTTPServer):
    allow_reuse_address = True
    daemon_threads = True


def _parse_qs_int(qs: Dict[str, List[str]], key: str, default: int, lo: int, hi: int) -> int:
    raw = qs.get(key, [None])[0]
    if raw is None:
        return default
    try:
        val = int(raw)
    except ValueError:
        return default
    return max(lo, min(hi, val))


def _parse_qs_float(
    qs: Dict[str, List[str]], key: str, default: float, lo: float, hi: float
) -> float:
    raw = qs.get(key, [None])[0]
    if raw is None:
        return default
    try:
        val = float(raw)
    except ValueError:
        return default
    return max(lo, min(hi, val))


class CalibrationProbeHandler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, format: str, *args: Any) -> None:
        # Silence per-request stdout/stderr logging during high-rate benchmarks.
        return

    def _send_json(
        self,
        status: int,
        payload: Dict[str, Any],
        extra_headers: Optional[Dict[str, str]] = None,
    ) -> None:
        body = json.dumps(payload).encode("utf-8")
        try:
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Connection", "close")
            if extra_headers:
                for k, v in extra_headers.items():
                    self.send_header(k, v)
            self.end_headers()
            self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError, OSError):
            # Expected when a timeout calibration client closes the socket early.
            pass

    def _drain_body(self) -> None:
        cl_raw = self.headers.get("Content-Length")
        if not cl_raw:
            return
        try:
            cl = int(cl_raw)
        except ValueError:
            return
        if cl > 0:
            try:
                self.rfile.read(min(cl, 1024 * 1024))
            except OSError:
                pass

    def _handle_alloc_peak(self, qs: Dict[str, List[str]]) -> None:
        mb = _parse_qs_int(qs, "mb", 64, 1, 512)
        hold_secs = _parse_qs_float(qs, "hold_secs", 4.0, 0.0, 30.0)
        total_bytes = mb * 1024 * 1024
        buf = bytearray(total_bytes)
        touched_pages = 0
        for off in range(0, total_bytes, 4096):
            buf[off] = (off >> 12) & 0xFF
            touched_pages += 1
        if hold_secs > 0:
            time.sleep(hold_secs)
        checksum = int(buf[0] ^ buf[-1])
        del buf
        gc.collect()
        self._send_json(
            200,
            {
                "ok": True,
                "allocated_mb": mb,
                "hold_secs": hold_secs,
                "touched_pages": touched_pages,
                "checksum": checksum,
            },
        )

    def _handle_cpu_peak(self, qs: Dict[str, List[str]]) -> None:
        secs = _parse_qs_float(qs, "secs", 4.0, 0.1, 30.0)
        start = time.monotonic()
        deadline = start + secs
        acc = 1
        iterations = 0
        while time.monotonic() < deadline:
            # Tight inner batch so monotonic() overhead stays negligible.
            for i in range(1, 2000):
                acc = (acc * 1103515245 + i) & 0x7FFFFFFF
            iterations += 2000
        actual = round(time.monotonic() - start, 3)
        self._send_json(
            200,
            {
                "ok": True,
                "burned_secs": actual,
                "iterations": iterations,
                "digest": acc,
            },
        )

    def do_GET(self) -> None:
        parsed = urllib.parse.urlparse(self.path)
        qs = urllib.parse.parse_qs(parsed.query)
        if parsed.path in ("/fast", "/health", "/health/ready"):
            self._send_json(200, {"ok": True})
        elif parsed.path == "/timeout":
            delay_ms = _parse_qs_int(qs, "delay_ms", 1500, 0, 30000)
            time.sleep(delay_ms / 1000.0)
            self._send_json(200, {"ok": True, "delay_ms": delay_ms})
        elif parsed.path == "/model-call":
            wait_ms = _parse_qs_int(qs, "wait_ms", 250, 0, 30000)
            time.sleep(wait_ms / 1000.0)
            self._send_json(
                200,
                {"ok": True, "model_wait_ms": wait_ms},
                extra_headers={"X-Nookrel-Model-Wait-Ms": str(wait_ms)},
            )
        elif parsed.path == "/alloc-peak":
            self._handle_alloc_peak(qs)
        elif parsed.path == "/cpu-peak":
            self._handle_cpu_peak(qs)
        else:
            self._send_json(404, {"ok": False, "error": "not_found"})

    def do_POST(self) -> None:
        self._drain_body()
        parsed = urllib.parse.urlparse(self.path)
        qs = urllib.parse.parse_qs(parsed.query)
        if parsed.path == "/alloc-peak":
            self._handle_alloc_peak(qs)
        elif parsed.path == "/cpu-peak":
            self._handle_cpu_peak(qs)
        else:
            self._send_json(404, {"ok": False, "error": "not_found"})


def run_calibration_probe_server(args: argparse.Namespace) -> int:
    server = ReusableThreadingHTTPServer((args.host, int(args.port)), CalibrationProbeHandler)
    actual_port = server.server_address[1]

    def _shutdown(_signum: int, _frame: Any) -> None:
        threading.Thread(target=server.shutdown, daemon=True).start()

    signal.signal(signal.SIGTERM, _shutdown)
    signal.signal(signal.SIGINT, _shutdown)

    if args.ready_file:
        rp = Path(args.ready_file)
        rp.parent.mkdir(parents=True, exist_ok=True)
        rp.write_text(f"{os.getpid()} {actual_port}\n", encoding="utf-8")

    print(
        json.dumps(
            {
                "event": "calibration_probe_ready",
                "pid": os.getpid(),
                "host": args.host,
                "port": actual_port,
            }
        ),
        flush=True,
    )
    try:
        server.serve_forever(poll_interval=0.2)
    finally:
        server.server_close()
    return 0


# =============================================================================
# Shared HTTP Request Execution
# =============================================================================


def execute_single_http_request(
    url: str,
    method: str = "GET",
    headers: Optional[Dict[str, str]] = None,
    body: Optional[bytes] = None,
    timeout_secs: float = 5.0,
    expected_statuses: Tuple[int, ...] = (200,),
    insecure_tls: bool = False,
) -> Dict[str, Any]:
    parsed = urllib.parse.urlparse(url)
    scheme = parsed.scheme.lower()
    host = parsed.hostname or "127.0.0.1"
    port = parsed.port or (443 if scheme == "https" else 80)
    target_path = parsed.path or "/"
    if parsed.query:
        target_path = f"{target_path}?{parsed.query}"

    req_headers: Dict[str, str] = {"Connection": "close"}
    if headers:
        req_headers.update(headers)
    if body is not None and "Content-Length" not in req_headers:
        req_headers["Content-Length"] = str(len(body))

    t0 = time.monotonic()
    conn: Optional[http.client.HTTPConnection] = None
    try:
        if scheme == "https":
            ctx = (
                ssl._create_unverified_context()
                if insecure_tls
                else ssl.create_default_context()
            )
            conn = http.client.HTTPSConnection(host, port, timeout=timeout_secs, context=ctx)
        else:
            conn = http.client.HTTPConnection(host, port, timeout=timeout_secs)
        conn.request(method.upper(), target_path, body=body, headers=req_headers)
        resp = conn.getresponse()
        raw_body = resp.read()
        elapsed_ms = (time.monotonic() - t0) * 1000.0

        model_wait_ms = 0.0
        mw_hdr = resp.getheader("X-Nookrel-Model-Wait-Ms")
        if mw_hdr is not None:
            try:
                model_wait_ms = max(0.0, float(mw_hdr))
            except ValueError:
                model_wait_ms = 0.0
        else:
            # Fallback: inspect JSON body only when Content-Type is JSON and small
            ct = (resp.getheader("Content-Type") or "").lower()
            if "json" in ct and len(raw_body) <= 8192:
                try:
                    parsed_body = json.loads(raw_body.decode("utf-8", errors="replace"))
                    if isinstance(parsed_body, dict) and "model_wait_ms" in parsed_body:
                        model_wait_ms = max(0.0, float(parsed_body["model_wait_ms"]))
                except (ValueError, TypeError):
                    pass

        if resp.status in expected_statuses:
            return {
                "outcome": "ok",
                "status": resp.status,
                "latency_ms": elapsed_ms,
                "model_wait_ms": model_wait_ms,
                "bytes": len(raw_body),
            }
        return {
            "outcome": "http_error",
            "status": resp.status,
            "latency_ms": elapsed_ms,
            "model_wait_ms": model_wait_ms,
            "error": f"unexpected HTTP status {resp.status}",
        }
    except (TimeoutError, socket.timeout) as exc:
        elapsed_ms = (time.monotonic() - t0) * 1000.0
        return {
            "outcome": "timeout",
            "status": None,
            "latency_ms": elapsed_ms,
            "model_wait_ms": 0.0,
            "error": str(exc) or "request timed out",
        }
    except (OSError, http.client.HTTPException) as exc:
        elapsed_ms = (time.monotonic() - t0) * 1000.0
        # Some OS/stdlib wrappers surface timeouts as OSError("timed out")
        is_to = "timed out" in str(exc).lower()
        return {
            "outcome": "timeout" if is_to else "conn_error",
            "status": None,
            "latency_ms": elapsed_ms,
            "model_wait_ms": 0.0,
            "error": str(exc),
        }
    finally:
        if conn is not None:
            try:
                conn.close()
            except OSError:
                pass


def run_http_batch(
    url: str,
    count: int,
    concurrency: int,
    timeout_secs: float,
    method: str = "GET",
    headers: Optional[Dict[str, str]] = None,
    body: Optional[bytes] = None,
    expected_statuses: Tuple[int, ...] = (200,),
    insecure_tls: bool = False,
) -> Dict[str, Any]:
    workers = max(1, min(concurrency, max(1, count)))
    t0 = time.monotonic()
    outcomes: List[Dict[str, Any]] = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
        futs = [
            pool.submit(
                execute_single_http_request,
                url,
                method,
                headers,
                body,
                timeout_secs,
                expected_statuses,
                insecure_tls,
            )
            for _ in range(count)
        ]
        for fut in concurrent.futures.as_completed(futs):
            outcomes.append(fut.result())
    duration = max(0.0001, time.monotonic() - t0)
    return aggregate_request_outcomes(outcomes, duration)


# =============================================================================
# Mode 2: Calibration Driver (runs on EC-23 against EC-22 probe)
# =============================================================================


def run_calibration_mode(args: argparse.Namespace) -> int:
    if not args.base_url:
        print("error: --base-url is required for --mode calibration", file=sys.stderr)
        return 2
    min_samples = int(args.min_samples)
    normal_count = int(args.normal_count)
    if normal_count < min_samples:
        print(
            f"error: --normal-count ({normal_count}) is below --min-samples ({min_samples})",
            file=sys.stderr,
        )
        return 2

    base = args.base_url.rstrip("/")
    started_at_ms = int(time.time() * 1000)

    alloc_spike: Optional[Dict[str, Any]] = None
    cpu_spike: Optional[Dict[str, Any]] = None

    if not args.skip_spikes:
        alloc_url = f"{base}/alloc-peak?mb={int(args.alloc_mb)}&hold_secs={float(args.alloc_hold_secs)}"
        alloc_spike = execute_single_http_request(
            alloc_url,
            method="POST",
            timeout_secs=float(args.alloc_hold_secs) + 30.0,
        )
        time.sleep(1.2)
        cpu_url = f"{base}/cpu-peak?secs={float(args.cpu_secs)}"
        cpu_spike = execute_single_http_request(
            cpu_url,
            method="POST",
            timeout_secs=float(args.cpu_secs) + 30.0,
        )
        time.sleep(1.0)

    normal_stats = run_http_batch(
        url=f"{base}/fast",
        count=normal_count,
        concurrency=int(args.concurrency),
        timeout_secs=float(args.timeout_ms) / 1000.0,
    )

    timeout_count_req = int(args.timeout_count)
    timeout_stats = run_http_batch(
        url=f"{base}/timeout?delay_ms={int(args.timeout_delay_ms)}",
        count=timeout_count_req,
        concurrency=min(int(args.concurrency), max(1, timeout_count_req)),
        timeout_secs=float(args.client_timeout_ms) / 1000.0,
    )

    model_count_req = int(args.model_count)
    model_wait_cfg = int(args.model_wait_ms)
    model_stats = run_http_batch(
        url=f"{base}/model-call?wait_ms={model_wait_cfg}",
        count=model_count_req,
        concurrency=min(int(args.concurrency), max(1, model_count_req)),
        timeout_secs=max(5.0, (model_wait_cfg + 3000) / 1000.0),
    )

    total_reqs = (
        normal_stats["total_requests"]
        + timeout_stats["total_requests"]
        + model_stats["total_requests"]
    )
    total_ok = (
        normal_stats["ok_count"] + timeout_stats["ok_count"] + model_stats["ok_count"]
    )
    total_timeouts = (
        normal_stats["timeout_count"]
        + timeout_stats["timeout_count"]
        + model_stats["timeout_count"]
    )
    total_errors = (
        normal_stats["error_count"]
        + timeout_stats["error_count"]
        + model_stats["error_count"]
    )
    combined_failure_pct = (
        (total_timeouts + total_errors) / total_reqs * 100.0 if total_reqs > 0 else 0.0
    )

    checks: List[Dict[str, Any]] = []
    if not args.skip_spikes:
        checks.append(
            {
                "name": "alloc_spike_triggered",
                "passed": bool(alloc_spike and alloc_spike.get("outcome") == "ok"),
                "detail": alloc_spike,
            }
        )
        checks.append(
            {
                "name": "cpu_spike_triggered",
                "passed": bool(cpu_spike and cpu_spike.get("outcome") == "ok"),
                "detail": cpu_spike,
            }
        )
    checks.append(
        {
            "name": "normal_min_samples_and_zero_failures",
            "passed": normal_stats["ok_count"] >= min_samples
            and normal_stats["failure_rate_pct"] == 0.0,
            "detail": {
                "ok_count": normal_stats["ok_count"],
                "min_samples": min_samples,
                "failure_rate_pct": normal_stats["failure_rate_pct"],
            },
        }
    )
    checks.append(
        {
            "name": "timeouts_strictly_counted_as_failures",
            "passed": timeout_stats["timeout_count"] == timeout_count_req
            and timeout_stats["ok_count"] == 0
            and timeout_stats["failure_rate_pct"] == 100.0
            and total_timeouts >= timeout_count_req
            and combined_failure_pct > 0.0,
            "detail": {
                "expected_timeouts": timeout_count_req,
                "observed_timeouts": timeout_stats["timeout_count"],
                "timeout_batch_failure_rate_pct": timeout_stats["failure_rate_pct"],
                "combined_failure_rate_pct": round(combined_failure_pct, 3),
            },
        }
    )
    model_p50_total = model_stats["latency_ms"]["p50"]
    model_p50_wait = model_stats["model_wait_ms"]["p50"]
    model_p50_app = model_stats["app_only_ms"]["p50"]
    checks.append(
        {
            "name": "model_wait_separated_from_app_latency",
            "passed": model_stats["ok_count"] == model_count_req
            and model_p50_wait is not None
            and model_p50_wait >= model_wait_cfg * 0.9
            and model_p50_total is not None
            and model_p50_app is not None
            and model_p50_app < model_p50_total
            and (model_p50_total - model_p50_app) >= model_wait_cfg * 0.85,
            "detail": {
                "ok_count": model_stats["ok_count"],
                "total_p50_ms": model_p50_total,
                "model_wait_p50_ms": model_p50_wait,
                "app_only_p50_ms": model_p50_app,
            },
        }
    )

    all_passed = all(c["passed"] for c in checks)
    ended_at_ms = int(time.time() * 1000)
    report: Dict[str, Any] = {
        "schema_version": 1,
        "mode": "calibration",
        "base_url": base,
        "started_at_ms": started_at_ms,
        "ended_at_ms": ended_at_ms,
        "config": {
            "min_samples": min_samples,
            "normal_count": normal_count,
            "timeout_count": timeout_count_req,
            "timeout_delay_ms": int(args.timeout_delay_ms),
            "client_timeout_ms": int(args.client_timeout_ms),
            "model_count": model_count_req,
            "model_wait_ms": model_wait_cfg,
            "alloc_mb": int(args.alloc_mb),
            "alloc_hold_secs": float(args.alloc_hold_secs),
            "cpu_secs": float(args.cpu_secs),
            "concurrency": int(args.concurrency),
        },
        "ok": all_passed,
        "checks": checks,
        "alloc_spike": alloc_spike,
        "cpu_spike": cpu_spike,
        "normal_requests": normal_stats,
        "timeout_requests": timeout_stats,
        "model_requests": {
            "total_requests": model_stats["total_requests"],
            "ok_count": model_stats["ok_count"],
            "timeout_count": model_stats["timeout_count"],
            "error_count": model_stats["error_count"],
            "failure_rate_pct": model_stats["failure_rate_pct"],
            "total_ms": model_stats["latency_ms"],
            "model_wait_ms": model_stats["model_wait_ms"],
            "app_only_ms": model_stats["app_only_ms"],
        },
        "combined": {
            "total_requests": total_reqs,
            "total_ok": total_ok,
            "total_timeouts": total_timeouts,
            "total_errors": total_errors,
            "failure_rate_pct": round(combined_failure_pct, 3),
        },
    }

    if args.out:
        write_json_atomic(Path(args.out), report)
    else:
        print(json.dumps(report, indent=2))
    return 0 if all_passed else 1


# =============================================================================
# Mode 3: Generic HTTP Percentile Benchmark
# =============================================================================


def run_http_bench_mode(args: argparse.Namespace) -> int:
    if not args.url:
        print("error: --url is required for --mode http-bench", file=sys.stderr)
        return 2
    min_samples = int(args.min_samples)
    count = int(args.count)
    if count < min_samples:
        print(
            f"error: --count ({count}) is below --min-samples ({min_samples})",
            file=sys.stderr,
        )
        return 2

    headers: Dict[str, str] = {}
    if args.headers_json:
        parsed_hdrs = json.loads(args.headers_json)
        if not isinstance(parsed_hdrs, dict):
            print("error: --headers-json must be a JSON object", file=sys.stderr)
            return 2
        headers = {str(k): str(v) for k, v in parsed_hdrs.items()}

    body_bytes = args.body.encode("utf-8") if args.body is not None else None
    expected_statuses = tuple(
        int(s.strip()) for s in str(args.expected_status).split(",") if s.strip()
    )

    started_at_ms = int(time.time() * 1000)
    stats = run_http_batch(
        url=args.url,
        count=count,
        concurrency=int(args.concurrency),
        timeout_secs=float(args.timeout_ms) / 1000.0,
        method=args.method,
        headers=headers,
        body=body_bytes,
        expected_statuses=expected_statuses or (200,),
        insecure_tls=bool(args.insecure_tls),
    )
    ended_at_ms = int(time.time() * 1000)

    passed = stats["ok_count"] >= min_samples and stats["failure_rate_pct"] == 0.0
    report: Dict[str, Any] = {
        "schema_version": 1,
        "mode": "http-bench",
        "url": args.url,
        "method": args.method.upper(),
        "started_at_ms": started_at_ms,
        "ended_at_ms": ended_at_ms,
        "min_samples": min_samples,
        "concurrency": int(args.concurrency),
        "timeout_ms": int(args.timeout_ms),
        "ok": passed,
        **stats,
    }

    if args.out:
        write_json_atomic(Path(args.out), report)
    else:
        print(json.dumps(report, indent=2))
    if args.allow_failures:
        return 0
    return 0 if passed else 1


# =============================================================================
# Mode 4: Real TCP + Optional HTTP RTT Measurement (>=100 samples)
# =============================================================================


def run_rtt_mode(args: argparse.Namespace) -> int:
    if not args.host or not args.port:
        print("error: --host and --port are required for --mode rtt", file=sys.stderr)
        return 2
    min_samples = int(args.min_samples)
    count = int(args.count)
    if count < min_samples:
        print(
            f"error: --count ({count}) is below --min-samples ({min_samples})",
            file=sys.stderr,
        )
        return 2

    host = str(args.host)
    port = int(args.port)
    timeout_secs = float(args.timeout_ms) / 1000.0
    do_http = bool(args.path) and not bool(args.tcp_only)
    http_path = str(args.path) if do_http else ""

    started_at_ms = int(time.time() * 1000)
    tcp_samples: List[float] = []
    http_samples: List[float] = []
    ok_count = 0
    timeout_count = 0
    error_count = 0

    for _ in range(count):
        t0 = time.monotonic()
        sock: Optional[socket.socket] = None
        try:
            sock = socket.create_connection((host, port), timeout=timeout_secs)
            tcp_ms = (time.monotonic() - t0) * 1000.0
            tcp_samples.append(round(tcp_ms, 3))

            if do_http:
                th0 = time.monotonic()
                req = (
                    f"GET {http_path} HTTP/1.1\r\n"
                    f"Host: {host}:{port}\r\n"
                    f"Connection: close\r\n\r\n"
                ).encode("ascii")
                sock.sendall(req)
                buf = b""
                while True:
                    chunk = sock.recv(4096)
                    if not chunk:
                        break
                    buf += chunk
                    if len(buf) > 65536:
                        break
                http_ms = (time.monotonic() - th0) * 1000.0
                if b" 200 " in buf[:64]:
                    http_samples.append(round(http_ms, 3))
                    ok_count += 1
                else:
                    error_count += 1
            else:
                ok_count += 1
        except (TimeoutError, socket.timeout):
            timeout_count += 1
        except OSError as exc:
            if "timed out" in str(exc).lower():
                timeout_count += 1
            else:
                error_count += 1
        finally:
            if sock is not None:
                try:
                    sock.close()
                except OSError:
                    pass

    ended_at_ms = int(time.time() * 1000)
    failed = timeout_count + error_count
    failure_rate_pct = (failed / count * 100.0) if count > 0 else 0.0
    passed = ok_count >= min_samples and failed == 0

    report: Dict[str, Any] = {
        "schema_version": 1,
        "mode": "rtt",
        "host": host,
        "port": port,
        "path": http_path if do_http else None,
        "started_at_ms": started_at_ms,
        "ended_at_ms": ended_at_ms,
        "count": count,
        "min_samples": min_samples,
        "ok_count": ok_count,
        "timeout_count": timeout_count,
        "error_count": error_count,
        "failure_rate_pct": round(failure_rate_pct, 3),
        "ok": passed,
        "tcp_connect_ms": summarize_latencies(tcp_samples),
        "http_rtt_ms": summarize_latencies(http_samples) if do_http else None,
        "samples_ms": http_samples if do_http else tcp_samples,
    }

    if args.out:
        write_json_atomic(Path(args.out), report)
    else:
        print(json.dumps(report, indent=2))
    return 0 if passed else 1


def build_arg_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        description="Nookrel performance load generator, RTT probe & calibration server."
    )
    p.add_argument(
        "--serve-calibration-probe",
        action="store_true",
        help="Run built-in calibration probe HTTP server",
    )
    p.add_argument(
        "--mode",
        choices=["calibration", "http-bench", "rtt"],
        default=None,
        help="Client benchmark mode",
    )
    p.add_argument("--host", type=str, default="0.0.0.0", help="Server bind host or RTT target host")
    p.add_argument("--port", type=int, default=18089, help="Server bind port or RTT target port")
    p.add_argument("--path", type=str, default=None, help="Optional HTTP GET path for --mode rtt")
    p.add_argument("--tcp-only", action="store_true", help="Measure TCP connect RTT only in --mode rtt")
    p.add_argument("--ready-file", type=str, default=None, help="File written when probe server is listening")

    p.add_argument("--base-url", type=str, default=None, help="Calibration probe base URL")
    p.add_argument("--url", type=str, default=None, help="Full target URL for --mode http-bench")
    p.add_argument("--method", type=str, default="GET", help="HTTP method for --mode http-bench")
    p.add_argument("--headers-json", type=str, default=None, help="JSON object of HTTP headers")
    p.add_argument("--body", type=str, default=None, help="Optional HTTP request body string")
    p.add_argument(
        "--expected-status",
        type=str,
        default="200",
        help="Comma-separated expected HTTP status codes (default: 200)",
    )
    p.add_argument("--insecure-tls", action="store_true", help="Skip TLS cert check for local self-signed HTTPS")

    p.add_argument("--count", type=int, default=100, help="Request/sample count for http-bench or rtt")
    p.add_argument("--concurrency", type=int, default=4, help="Concurrent worker threads (default: 4)")
    p.add_argument("--timeout-ms", type=int, default=5000, help="Normal request socket timeout (ms)")
    p.add_argument(
        "--min-samples",
        type=int,
        default=100,
        help="Minimum required samples for percentile validity (default: 100)",
    )
    p.add_argument(
        "--allow-failures",
        action="store_true",
        help="Return exit code 0 in http-bench even when failure_rate_pct > 0 (still records failures)",
    )

    # Calibration-specific tuning
    p.add_argument("--normal-count", type=int, default=110, help="Normal /fast request count")
    p.add_argument("--timeout-count", type=int, default=10, help="Deliberate timeout probe count")
    p.add_argument("--timeout-delay-ms", type=int, default=1500, help="Server delay for /timeout probe")
    p.add_argument("--client-timeout-ms", type=int, default=300, help="Client timeout for /timeout probe")
    p.add_argument("--model-count", type=int, default=10, help="External model-wait probe count")
    p.add_argument("--model-wait-ms", type=int, default=250, help="Simulated model wait duration (ms)")
    p.add_argument("--alloc-mb", type=int, default=64, help="Known memory peak allocation (MiB)")
    p.add_argument("--alloc-hold-secs", type=float, default=4.0, help="Memory peak hold duration (s)")
    p.add_argument("--cpu-secs", type=float, default=4.0, help="CPU burn peak duration (s)")
    p.add_argument("--skip-spikes", action="store_true", help="Skip /alloc-peak and /cpu-peak triggers")

    p.add_argument("--out", type=str, default=None, help="Output JSON path (stdout if omitted)")
    return p


def main(argv: Optional[List[str]] = None) -> int:
    parser = build_arg_parser()
    args = parser.parse_args(argv)
    if args.serve_calibration_probe:
        return run_calibration_probe_server(args)
    if args.mode == "calibration":
        return run_calibration_mode(args)
    if args.mode == "http-bench":
        return run_http_bench_mode(args)
    if args.mode == "rtt":
        return run_rtt_mode(args)
    parser.print_help(sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
