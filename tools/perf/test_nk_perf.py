#!/usr/bin/env python3
"""
Unit & loopback smoke tests for Nookrel performance tools:
- tools/perf/nk-perf-sampler.py
- tools/perf/nk-perf-loadgen.py

Runs on both Linux and Windows with Python 3 stdlib only:
    python3 -m unittest tools/perf/test_nk_perf.py
"""

from __future__ import annotations

import importlib.util
import json
import tempfile
import threading
import unittest
from pathlib import Path
from typing import Any

PERF_DIR = Path(__file__).resolve().parent


def load_module(name: str, filename: str) -> Any:
    spec = importlib.util.spec_from_file_location(name, PERF_DIR / filename)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


sampler = load_module("nk_perf_sampler", "nk-perf-sampler.py")
loadgen = load_module("nk_perf_loadgen", "nk-perf-loadgen.py")


class TestSamplerParsingAndSummary(unittest.TestCase):
    def test_percentile_calculation(self) -> None:
        self.assertIsNone(sampler.percentile([], 95))
        self.assertEqual(sampler.percentile([42.0], 99), 42.0)
        vals = [float(i) for i in range(1, 101)]
        self.assertAlmostEqual(sampler.percentile(vals, 50.0), 50.5, places=3)
        self.assertAlmostEqual(sampler.percentile(vals, 95.0), 95.05, places=3)
        self.assertAlmostEqual(sampler.percentile(vals, 99.0), 99.01, places=3)
        self.assertAlmostEqual(sampler.percentile(vals, 100.0), 100.0, places=3)

    def test_parse_proc_status(self) -> None:
        sample = (
            "Name:\tnookrel\n"
            "State:\tS (sleeping)\n"
            "VmSize:\t  123456 kB\n"
            "VmHWM:\t   92160 kB\n"
            "VmRSS:\t   28672 kB\n"
            "Threads:\t8\n"
        )
        parsed = sampler.parse_proc_status(sample)
        self.assertEqual(parsed["rss_bytes"], 28672 * 1024)
        self.assertEqual(parsed["hwm_bytes"], 92160 * 1024)
        self.assertEqual(parsed["threads"], 8)

    def test_parse_proc_stat_with_spaces_and_parens_in_comm(self) -> None:
        # Fields 1..15: pid (comm) state ppid pgrp session tty tpgid flags minflt cminflt majflt cmajflt utime stime
        stat_line = "4321 (nookrel (tokio) worker) S 1 4321 4321 0 -1 4194304 100 0 2 0 1234 567 0 0 20 0 8 0 999\n"
        parsed = sampler.parse_proc_stat(stat_line)
        self.assertEqual(parsed, (1234, 567))

    def test_parse_proc_host_stat(self) -> None:
        host_stat = "cpu  1000 50 300 8000 100 0 50 0 0 0\ncpu0 500 25 150 4000 50 0 25 0 0 0\n"
        busy, total = sampler.parse_proc_host_stat(host_stat)
        self.assertEqual(total, 9500)
        self.assertEqual(busy, 1400)

    def test_parse_proc_io_and_meminfo_and_cgroup(self) -> None:
        io_txt = "rchar: 1000\nwchar: 2000\nread_bytes: 40960\nwrite_bytes: 81920\n"
        io_map = sampler.parse_proc_io(io_txt)
        self.assertEqual(io_map["read_bytes"], 40960)
        self.assertEqual(io_map["write_bytes"], 81920)

        mem_txt = (
            "MemTotal:        1003520 kB\n"
            "MemFree:          120000 kB\n"
            "MemAvailable:     740000 kB\n"
            "SwapTotal:             0 kB\n"
            "SwapFree:              0 kB\n"
        )
        mem = sampler.parse_proc_meminfo(mem_txt)
        self.assertEqual(mem["MemAvailable"], 740000 * 1024)
        self.assertEqual(mem["SwapTotal"], 0)
        self.assertEqual(mem["SwapFree"], 0)

        cg_txt = "0::/system.slice/docker-0123456789abcdef.scope\n"
        self.assertEqual(
            sampler.parse_proc_cgroup_v2(cg_txt),
            "/system.slice/docker-0123456789abcdef.scope",
        )

    def test_summarize_samples(self) -> None:
        rows = [
            {
                "elapsed_secs": 0.0,
                "rss_mib": 20.0,
                "hwm_mib": 20.0,
                "cgroup_mem_current_mib": 22.0,
                "cgroup_mem_peak_mib": 22.0,
                "cpu_pct": None,
                "host_cpu_pct": None,
                "disk_read_bytes": 1000,
                "disk_write_bytes": 2000,
                "wal_bytes": 4096,
                "db_bytes": 1048576,
                "open_fds": 14,
                "mem_available_mib": 700.0,
                "swap_used_mib": 0.0,
            },
            {
                "elapsed_secs": 1.0,
                "rss_mib": 84.0,
                "hwm_mib": 85.5,
                "cgroup_mem_current_mib": 86.0,
                "cgroup_mem_peak_mib": 87.2,
                "cpu_pct": 94.5,
                "host_cpu_pct": 98.0,
                "disk_read_bytes": 5000,
                "disk_write_bytes": 10000,
                "wal_bytes": 16384,
                "db_bytes": 1048576,
                "open_fds": 18,
                "mem_available_mib": 635.0,
                "swap_used_mib": 0.0,
            },
            {
                "elapsed_secs": 2.0,
                "rss_mib": 21.0,
                "hwm_mib": 85.5,
                "cgroup_mem_current_mib": 23.0,
                "cgroup_mem_peak_mib": 87.2,
                "cpu_pct": 2.5,
                "host_cpu_pct": 4.0,
                "disk_read_bytes": 6000,
                "disk_write_bytes": 14000,
                "wal_bytes": 8192,
                "db_bytes": 1048576,
                "open_fds": 15,
                "mem_available_mib": 698.0,
                "swap_used_mib": 0.0,
            },
        ]
        summary = sampler.summarize_samples(rows)
        self.assertEqual(summary["sample_count"], 3)
        self.assertEqual(summary["baseline_rss_mib"], 20.0)
        self.assertEqual(summary["rss_mib_max"], 84.0)
        self.assertEqual(summary["hwm_mib_peak"], 85.5)
        self.assertEqual(summary["cgroup_peak_mib"], 87.2)
        self.assertEqual(summary["cpu_pct_max"], 94.5)
        self.assertEqual(summary["wal_bytes_max"], 16384)
        self.assertEqual(summary["swap_used_mib_max"], 0.0)
        self.assertEqual(summary["disk_read_bytes_total"], 5000)
        self.assertEqual(summary["disk_write_bytes_total"], 12000)


class TestLoadgenAccountingAndLoopbackCalibration(unittest.TestCase):
    def test_timeout_and_model_wait_accounting(self) -> None:
        outcomes = [
            {"outcome": "ok", "status": 200, "latency_ms": 270.0, "model_wait_ms": 250.0},
            {"outcome": "ok", "status": 200, "latency_ms": 280.0, "model_wait_ms": 250.0},
            {"outcome": "timeout", "status": None, "latency_ms": 301.0, "model_wait_ms": 0.0},
            {"outcome": "http_error", "status": 503, "latency_ms": 15.0, "model_wait_ms": 0.0},
        ]
        agg = loadgen.aggregate_request_outcomes(outcomes, duration_secs=2.0)
        self.assertEqual(agg["total_requests"], 4)
        self.assertEqual(agg["ok_count"], 2)
        self.assertEqual(agg["timeout_count"], 1)
        self.assertEqual(agg["http_error_count"], 1)
        self.assertEqual(agg["failed_count"], 2)
        self.assertEqual(agg["failure_rate_pct"], 50.0)
        self.assertAlmostEqual(agg["latency_ms"]["p50"], 275.0, places=2)
        self.assertAlmostEqual(agg["model_wait_ms"]["p50"], 250.0, places=2)
        self.assertAlmostEqual(agg["app_only_ms"]["p50"], 25.0, places=2)

    def test_min_samples_strictly_enforced(self) -> None:
        rc_cal = loadgen.main(
            [
                "--mode",
                "calibration",
                "--base-url",
                "http://127.0.0.1:18089",
                "--normal-count",
                "50",
                "--min-samples",
                "100",
            ]
        )
        self.assertEqual(rc_cal, 2)

        rc_bench = loadgen.main(
            [
                "--mode",
                "http-bench",
                "--url",
                "http://127.0.0.1:18089/fast",
                "--count",
                "50",
                "--min-samples",
                "100",
            ]
        )
        self.assertEqual(rc_bench, 2)

        rc_rtt = loadgen.main(
            [
                "--mode",
                "rtt",
                "--host",
                "127.0.0.1",
                "--port",
                "18089",
                "--count",
                "50",
                "--min-samples",
                "100",
            ]
        )
        self.assertEqual(rc_rtt, 2)

    def test_loopback_calibration_probe_http_bench_and_rtt(self) -> None:
        server = loadgen.ReusableThreadingHTTPServer(
            ("127.0.0.1", 0), loadgen.CalibrationProbeHandler
        )
        port = server.server_address[1]
        thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True)
        thread.start()

        try:
            with tempfile.TemporaryDirectory() as tmpdir:
                cal_out = Path(tmpdir) / "cal.json"
                rc = loadgen.main(
                    [
                        "--mode",
                        "calibration",
                        "--base-url",
                        f"http://127.0.0.1:{port}",
                        "--normal-count",
                        "100",
                        "--timeout-count",
                        "4",
                        "--timeout-delay-ms",
                        "450",
                        "--client-timeout-ms",
                        "100",
                        "--model-count",
                        "5",
                        "--model-wait-ms",
                        "80",
                        "--alloc-mb",
                        "4",
                        "--alloc-hold-secs",
                        "0.1",
                        "--cpu-secs",
                        "0.1",
                        "--concurrency",
                        "4",
                        "--min-samples",
                        "100",
                        "--out",
                        str(cal_out),
                    ]
                )
                self.assertEqual(rc, 0)
                cal_data = json.loads(cal_out.read_text(encoding="utf-8"))
                self.assertTrue(cal_data["ok"])
                self.assertEqual(cal_data["normal_requests"]["ok_count"], 100)
                self.assertEqual(cal_data["normal_requests"]["failure_rate_pct"], 0.0)
                self.assertEqual(cal_data["timeout_requests"]["timeout_count"], 4)
                self.assertEqual(cal_data["timeout_requests"]["failure_rate_pct"], 100.0)
                self.assertEqual(cal_data["model_requests"]["ok_count"], 5)
                self.assertGreaterEqual(cal_data["model_requests"]["model_wait_ms"]["p50"], 75.0)
                self.assertLess(
                    cal_data["model_requests"]["app_only_ms"]["p50"],
                    cal_data["model_requests"]["total_ms"]["p50"],
                )
                self.assertEqual(cal_data["combined"]["total_timeouts"], 4)
                self.assertGreater(cal_data["combined"]["failure_rate_pct"], 0.0)

                bench_out = Path(tmpdir) / "bench.json"
                rc2 = loadgen.main(
                    [
                        "--mode",
                        "http-bench",
                        "--url",
                        f"http://127.0.0.1:{port}/fast",
                        "--count",
                        "100",
                        "--concurrency",
                        "4",
                        "--min-samples",
                        "100",
                        "--out",
                        str(bench_out),
                    ]
                )
                self.assertEqual(rc2, 0)
                bench_data = json.loads(bench_out.read_text(encoding="utf-8"))
                self.assertTrue(bench_data["ok"])
                self.assertEqual(bench_data["ok_count"], 100)
                self.assertEqual(bench_data["failure_rate_pct"], 0.0)

                rtt_out = Path(tmpdir) / "rtt.json"
                rc3 = loadgen.main(
                    [
                        "--mode",
                        "rtt",
                        "--host",
                        "127.0.0.1",
                        "--port",
                        str(port),
                        "--path",
                        "/fast",
                        "--count",
                        "100",
                        "--min-samples",
                        "100",
                        "--out",
                        str(rtt_out),
                    ]
                )
                self.assertEqual(rc3, 0)
                rtt_data = json.loads(rtt_out.read_text(encoding="utf-8"))
                self.assertTrue(rtt_data["ok"])
                self.assertEqual(rtt_data["ok_count"], 100)
                self.assertEqual(rtt_data["tcp_connect_ms"]["count"], 100)
                self.assertEqual(rtt_data["http_rtt_ms"]["count"], 100)
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=2.0)


if __name__ == "__main__":
    unittest.main()
