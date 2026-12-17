#!/usr/bin/env python3
"""
Nookrel 1 Hz Performance & Resource Sampler (T154+, PRD §14.2).

Zero external dependencies (Python 3 stdlib only). Runs on Debian/Linux hosts
for both Native processes (`--pid`) and Docker single-container deployments
(`--container`), capturing process RSS/VmHWM, cgroup v2 memory.current &
memory.peak, process & host CPU %, disk I/O, SQLite DB & WAL size, open FDs,
and MemAvailable / SwapUsed (verifying Swap == 0).
"""

from __future__ import annotations

import argparse
import json
import math
import os
import signal
import subprocess
import sys
import threading
import time
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

MIB = 1024.0 * 1024.0


def round_opt(val: Optional[float], digits: int = 3) -> Optional[float]:
    if val is None or math.isnan(val) or math.isinf(val):
        return None
    return round(val, digits)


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


def parse_proc_status(text: str) -> Dict[str, int]:
    """Parse VmRSS and VmHWM (in bytes) from /proc/<pid>/status content."""
    out: Dict[str, int] = {}
    for line in text.splitlines():
        if ":" not in line:
            continue
        key, rest = line.split(":", 1)
        key = key.strip()
        if key not in ("VmRSS", "VmHWM", "VmSize", "Threads"):
            continue
        parts = rest.strip().split()
        if not parts:
            continue
        try:
            num = int(parts[0])
        except ValueError:
            continue
        unit = parts[1].lower() if len(parts) > 1 else ""
        if key == "Threads":
            out["threads"] = num
        else:
            mult = 1024 if unit == "kb" else (1024 * 1024 if unit == "mb" else 1)
            if key == "VmRSS":
                out["rss_bytes"] = num * mult
            elif key == "VmHWM":
                out["hwm_bytes"] = num * mult
            elif key == "VmSize":
                out["vmsize_bytes"] = num * mult
    return out


def parse_proc_stat(text: str) -> Optional[Tuple[int, int]]:
    """
    Parse (utime_ticks, stime_ticks) from /proc/<pid>/stat.
    Safely handles comm names containing spaces or parentheses via rfind(')').
    """
    rparen = text.rfind(")")
    if rparen == -1:
        return None
    tail = text[rparen + 1 :].strip().split()
    # Field 3 (state) is tail[0]; field 14 (utime) is tail[11]; field 15 (stime) is tail[12].
    if len(tail) < 13:
        return None
    try:
        utime = int(tail[11])
        stime = int(tail[12])
        return (utime, stime)
    except ValueError:
        return None


def parse_proc_host_stat(text: str) -> Optional[Tuple[int, int]]:
    """Parse aggregate host (busy_ticks, total_ticks) from /proc/stat."""
    for line in text.splitlines():
        if line.startswith("cpu "):
            parts = line.split()[1:]
            nums: List[int] = []
            for p in parts:
                try:
                    nums.append(int(p))
                except ValueError:
                    break
            if len(nums) < 4:
                return None
            idle = nums[3] + (nums[4] if len(nums) > 4 else 0)
            total = sum(nums)
            busy = max(0, total - idle)
            return (busy, total)
    return None


def parse_proc_io(text: str) -> Dict[str, int]:
    """Parse read_bytes and write_bytes from /proc/<pid>/io."""
    out: Dict[str, int] = {}
    for line in text.splitlines():
        if ":" not in line:
            continue
        key, rest = line.split(":", 1)
        key = key.strip()
        if key in ("read_bytes", "write_bytes", "rchar", "wchar"):
            try:
                out[key] = int(rest.strip())
            except ValueError:
                pass
    return out


def parse_proc_meminfo(text: str) -> Dict[str, int]:
    """Parse MemTotal, MemAvailable, SwapTotal, SwapFree (in bytes) from /proc/meminfo."""
    out: Dict[str, int] = {}
    wanted = ("MemTotal", "MemAvailable", "SwapTotal", "SwapFree")
    for line in text.splitlines():
        if ":" not in line:
            continue
        key, rest = line.split(":", 1)
        key = key.strip()
        if key not in wanted:
            continue
        parts = rest.strip().split()
        if not parts:
            continue
        try:
            num = int(parts[0])
        except ValueError:
            continue
        unit = parts[1].lower() if len(parts) > 1 else "kb"
        mult = 1024 if unit == "kb" else 1
        out[key] = num * mult
    return out


def parse_proc_cgroup_v2(text: str) -> Optional[str]:
    """Extract unified cgroup v2 relative path from /proc/<pid>/cgroup (line starting with '0::')."""
    for line in text.splitlines():
        line = line.strip()
        if line.startswith("0::"):
            rel = line[3:].strip()
            return rel if rel else "/"
    return None


def read_text_opt(path: Path) -> Optional[str]:
    try:
        return path.read_text(encoding="utf-8", errors="replace")
    except OSError:
        return None


def read_int_opt(path: Path) -> Optional[int]:
    txt = read_text_opt(path)
    if txt is None:
        return None
    s = txt.strip()
    if not s or s == "max":
        return None
    try:
        return int(s)
    except ValueError:
        return None


def inspect_docker_container(container: str) -> Tuple[int, str]:
    """Resolve (main_pid, full_container_id) via `docker inspect`."""
    proc = subprocess.run(
        ["docker", "inspect", "--format", "{{.State.Pid}} {{.Id}}", container],
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(
            f"docker inspect failed for container '{container}': {proc.stderr.strip() or proc.stdout.strip()}"
        )
    parts = proc.stdout.strip().split()
    if len(parts) < 2:
        raise RuntimeError(f"unexpected docker inspect output for '{container}': {proc.stdout!r}")
    pid = int(parts[0])
    full_id = parts[1]
    if pid <= 0:
        raise RuntimeError(f"container '{container}' is not running (State.Pid={pid})")
    return (pid, full_id)


def resolve_cgroup_dir(
    pid: int,
    full_container_id: Optional[str] = None,
    cgroup_root: Path = Path("/sys/fs/cgroup"),
) -> Optional[Path]:
    """Resolve host cgroup v2 directory for a PID / container."""
    candidates: List[Path] = []
    cg_text = read_text_opt(Path(f"/proc/{pid}/cgroup"))
    if cg_text:
        rel = parse_proc_cgroup_v2(cg_text)
        if rel:
            rel_stripped = rel.lstrip("/")
            if rel_stripped:
                candidates.append(cgroup_root / rel_stripped)
    if full_container_id:
        candidates.extend(
            [
                cgroup_root / "system.slice" / f"docker-{full_container_id}.scope",
                cgroup_root / "docker" / full_container_id,
            ]
        )
    for cand in candidates:
        if (cand / "memory.current").exists():
            return cand
    return None


def get_db_and_wal_bytes(data_dir: Optional[Path]) -> Tuple[int, int]:
    """Inspect nookrel.db and nookrel.db-wal file sizes (bytes)."""
    if data_dir is None:
        return (0, 0)
    db_path = data_dir / "nookrel.db"
    if not db_path.exists():
        alt = data_dir / "state" / "nookrel.db"
        if alt.exists():
            db_path = alt
    wal_path = Path(f"{db_path}-wal")
    db_bytes = 0
    wal_bytes = 0
    try:
        if db_path.exists():
            db_bytes = db_path.stat().st_size
    except OSError:
        pass
    try:
        if wal_path.exists():
            wal_bytes = wal_path.stat().st_size
    except OSError:
        pass
    return (db_bytes, wal_bytes)


def count_open_fds(pid: int) -> Optional[int]:
    try:
        return len(os.listdir(f"/proc/{pid}/fd"))
    except OSError:
        return None


def summarize_samples(samples: List[Dict[str, Any]]) -> Dict[str, Any]:
    """Compute aggregate summary statistics from collected 1 Hz samples."""
    if not samples:
        return {
            "sample_count": 0,
            "duration_secs": 0.0,
            "baseline_rss_mib": None,
            "rss_mib_min": None,
            "rss_mib_avg": None,
            "rss_mib_p95": None,
            "rss_mib_max": None,
            "hwm_mib_peak": None,
            "cgroup_current_mib_max": None,
            "cgroup_peak_mib": None,
            "cpu_pct_avg": None,
            "cpu_pct_p95": None,
            "cpu_pct_max": None,
            "host_cpu_pct_avg": None,
            "host_cpu_pct_max": None,
            "wal_bytes_max": 0,
            "db_bytes_max": 0,
            "open_fds_max": None,
            "mem_available_mib_min": None,
            "swap_used_mib_max": 0.0,
            "disk_read_bytes_total": 0,
            "disk_write_bytes_total": 0,
        }

    rss_vals = [float(s["rss_mib"]) for s in samples if s.get("rss_mib") is not None]
    hwm_vals = [float(s["hwm_mib"]) for s in samples if s.get("hwm_mib") is not None]
    cg_cur_vals = [
        float(s["cgroup_mem_current_mib"])
        for s in samples
        if s.get("cgroup_mem_current_mib") is not None
    ]
    cg_peak_vals = [
        float(s["cgroup_mem_peak_mib"])
        for s in samples
        if s.get("cgroup_mem_peak_mib") is not None
    ]
    cpu_vals = [float(s["cpu_pct"]) for s in samples if s.get("cpu_pct") is not None]
    host_cpu_vals = [
        float(s["host_cpu_pct"]) for s in samples if s.get("host_cpu_pct") is not None
    ]
    wal_vals = [int(s["wal_bytes"]) for s in samples if s.get("wal_bytes") is not None]
    db_vals = [int(s["db_bytes"]) for s in samples if s.get("db_bytes") is not None]
    fd_vals = [int(s["open_fds"]) for s in samples if s.get("open_fds") is not None]
    mem_avail_vals = [
        float(s["mem_available_mib"])
        for s in samples
        if s.get("mem_available_mib") is not None
    ]
    swap_vals = [
        float(s["swap_used_mib"]) for s in samples if s.get("swap_used_mib") is not None
    ]
    io_read_vals = [
        int(s["disk_read_bytes"]) for s in samples if s.get("disk_read_bytes") is not None
    ]
    io_write_vals = [
        int(s["disk_write_bytes"])
        for s in samples
        if s.get("disk_write_bytes") is not None
    ]

    duration_secs = float(samples[-1].get("elapsed_secs", 0.0))
    disk_read_total = (
        max(0, io_read_vals[-1] - io_read_vals[0]) if len(io_read_vals) >= 2 else 0
    )
    disk_write_total = (
        max(0, io_write_vals[-1] - io_write_vals[0]) if len(io_write_vals) >= 2 else 0
    )

    return {
        "sample_count": len(samples),
        "duration_secs": round(duration_secs, 3),
        "baseline_rss_mib": round_opt(rss_vals[0] if rss_vals else None),
        "rss_mib_min": round_opt(min(rss_vals) if rss_vals else None),
        "rss_mib_avg": round_opt(sum(rss_vals) / len(rss_vals) if rss_vals else None),
        "rss_mib_p95": round_opt(percentile(rss_vals, 95.0)),
        "rss_mib_max": round_opt(max(rss_vals) if rss_vals else None),
        "hwm_mib_peak": round_opt(max(hwm_vals) if hwm_vals else None),
        "cgroup_current_mib_max": round_opt(max(cg_cur_vals) if cg_cur_vals else None),
        "cgroup_peak_mib": round_opt(max(cg_peak_vals) if cg_peak_vals else None),
        "cpu_pct_avg": round_opt(sum(cpu_vals) / len(cpu_vals) if cpu_vals else None, 2),
        "cpu_pct_p95": round_opt(percentile(cpu_vals, 95.0), 2),
        "cpu_pct_max": round_opt(max(cpu_vals) if cpu_vals else None, 2),
        "host_cpu_pct_avg": round_opt(
            sum(host_cpu_vals) / len(host_cpu_vals) if host_cpu_vals else None, 2
        ),
        "host_cpu_pct_max": round_opt(max(host_cpu_vals) if host_cpu_vals else None, 2),
        "wal_bytes_max": max(wal_vals) if wal_vals else 0,
        "db_bytes_max": max(db_vals) if db_vals else 0,
        "open_fds_max": max(fd_vals) if fd_vals else None,
        "mem_available_mib_min": round_opt(min(mem_avail_vals) if mem_avail_vals else None),
        "swap_used_mib_max": round(max(swap_vals) if swap_vals else 0.0, 3),
        "disk_read_bytes_total": disk_read_total,
        "disk_write_bytes_total": disk_write_total,
    }


def write_json_atomic(path: Path, payload: Dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = path.with_name(f"{path.name}.tmp.{os.getpid()}")
    tmp_path.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    os.replace(tmp_path, path)


def get_clk_tck() -> float:
    try:
        return float(os.sysconf("SC_CLK_TCK"))
    except (AttributeError, ValueError, OSError):
        return 100.0


def run_sampler(args: argparse.Namespace) -> int:
    container_name: Optional[str] = args.container
    full_container_id: Optional[str] = None
    if container_name:
        pid, full_container_id = inspect_docker_container(container_name)
        mode = "container"
    elif args.pid is not None:
        pid = int(args.pid)
        mode = "native"
    else:
        print("error: must provide either --pid or --container", file=sys.stderr)
        return 2

    cgroup_dir = resolve_cgroup_dir(pid, full_container_id)
    data_dir = Path(args.data_dir) if args.data_dir else None
    interval_secs = max(0.05, float(args.interval_ms) / 1000.0)
    duration_secs = float(args.duration_secs) if args.duration_secs is not None else 0.0
    clk_tck = get_clk_tck()

    stop_event = threading.Event()

    def _handle_signal(_signum: int, _frame: Any) -> None:
        stop_event.set()

    signal.signal(signal.SIGTERM, _handle_signal)
    signal.signal(signal.SIGINT, _handle_signal)

    samples: List[Dict[str, Any]] = []
    started_at_ms = int(time.time() * 1000)
    start_mono = time.monotonic()

    prev_proc_ticks: Optional[int] = None
    prev_wall_mono: Optional[float] = None
    prev_host_stat: Optional[Tuple[int, int]] = None
    ready_touched = False

    tick_index = 0
    while True:
        now_mono = time.monotonic()
        now_ms = int(time.time() * 1000)
        elapsed = max(0.0, now_mono - start_mono)

        proc_status_txt = read_text_opt(Path(f"/proc/{pid}/status"))
        proc_stat_txt = read_text_opt(Path(f"/proc/{pid}/stat"))
        alive = proc_status_txt is not None and proc_stat_txt is not None

        status_map = parse_proc_status(proc_status_txt) if proc_status_txt else {}
        rss_bytes = status_map.get("rss_bytes")
        hwm_bytes = status_map.get("hwm_bytes")

        cpu_pct: Optional[float] = None
        if proc_stat_txt:
            parsed_stat = parse_proc_stat(proc_stat_txt)
            if parsed_stat is not None:
                cur_ticks = parsed_stat[0] + parsed_stat[1]
                if prev_proc_ticks is not None and prev_wall_mono is not None:
                    dt = now_mono - prev_wall_mono
                    if dt > 0.001:
                        delta_ticks = max(0, cur_ticks - prev_proc_ticks)
                        cpu_pct = (delta_ticks / clk_tck) / dt * 100.0
                prev_proc_ticks = cur_ticks
                prev_wall_mono = now_mono

        host_cpu_pct: Optional[float] = None
        host_stat_txt = read_text_opt(Path("/proc/stat"))
        if host_stat_txt:
            cur_host = parse_proc_host_stat(host_stat_txt)
            if cur_host is not None:
                if prev_host_stat is not None:
                    d_busy = max(0, cur_host[0] - prev_host_stat[0])
                    d_total = cur_host[1] - prev_host_stat[1]
                    if d_total > 0:
                        host_cpu_pct = (d_busy / d_total) * 100.0
                prev_host_stat = cur_host

        cg_cur_bytes: Optional[int] = None
        cg_peak_bytes: Optional[int] = None
        if cgroup_dir is not None:
            cg_cur_bytes = read_int_opt(cgroup_dir / "memory.current")
            cg_peak_bytes = read_int_opt(cgroup_dir / "memory.peak")

        io_txt = read_text_opt(Path(f"/proc/{pid}/io"))
        io_map = parse_proc_io(io_txt) if io_txt else {}

        meminfo_txt = read_text_opt(Path("/proc/meminfo"))
        meminfo_map = parse_proc_meminfo(meminfo_txt) if meminfo_txt else {}
        mem_avail_bytes = meminfo_map.get("MemAvailable")
        swap_total = meminfo_map.get("SwapTotal", 0)
        swap_free = meminfo_map.get("SwapFree", swap_total)
        swap_used_bytes = max(0, swap_total - swap_free)

        db_bytes, wal_bytes = get_db_and_wal_bytes(data_dir)
        open_fds = count_open_fds(pid) if alive else None

        sample: Dict[str, Any] = {
            "ts_unix_ms": now_ms,
            "elapsed_secs": round(elapsed, 3),
            "pid": pid,
            "alive": alive,
            "rss_bytes": rss_bytes,
            "rss_mib": round_opt(rss_bytes / MIB if rss_bytes is not None else None),
            "hwm_bytes": hwm_bytes,
            "hwm_mib": round_opt(hwm_bytes / MIB if hwm_bytes is not None else None),
            "cgroup_mem_current_bytes": cg_cur_bytes,
            "cgroup_mem_current_mib": round_opt(
                cg_cur_bytes / MIB if cg_cur_bytes is not None else None
            ),
            "cgroup_mem_peak_bytes": cg_peak_bytes,
            "cgroup_mem_peak_mib": round_opt(
                cg_peak_bytes / MIB if cg_peak_bytes is not None else None
            ),
            "cpu_pct": round_opt(cpu_pct, 2),
            "host_cpu_pct": round_opt(host_cpu_pct, 2),
            "disk_read_bytes": io_map.get("read_bytes"),
            "disk_write_bytes": io_map.get("write_bytes"),
            "wal_bytes": wal_bytes,
            "db_bytes": db_bytes,
            "open_fds": open_fds,
            "mem_available_mib": round_opt(
                mem_avail_bytes / MIB if mem_avail_bytes is not None else None
            ),
            "swap_used_mib": round(swap_used_bytes / MIB, 3),
        }
        samples.append(sample)

        if not ready_touched and args.ready_file:
            ready_p = Path(args.ready_file)
            ready_p.parent.mkdir(parents=True, exist_ok=True)
            ready_p.write_text(f"{pid}\n", encoding="utf-8")
            ready_touched = True

        if not alive:
            break
        if stop_event.is_set():
            break
        if duration_secs > 0.0 and elapsed >= duration_secs:
            break

        tick_index += 1
        next_target = start_mono + tick_index * interval_secs
        sleep_s = next_target - time.monotonic()
        if sleep_s > 0:
            if stop_event.wait(timeout=sleep_s):
                # Take one final capture upon SIGTERM so any recent peak is never missed
                if alive and read_text_opt(Path(f"/proc/{pid}/status")) is not None:
                    now_mono2 = time.monotonic()
                    now_ms2 = int(time.time() * 1000)
                    st2 = read_text_opt(Path(f"/proc/{pid}/status"))
                    sm2 = parse_proc_status(st2) if st2 else {}
                    rb2 = sm2.get("rss_bytes")
                    hb2 = sm2.get("hwm_bytes")
                    cg_c2 = read_int_opt(cgroup_dir / "memory.current") if cgroup_dir else None
                    cg_p2 = read_int_opt(cgroup_dir / "memory.peak") if cgroup_dir else None
                    db2, wal2 = get_db_and_wal_bytes(data_dir)
                    mi2 = read_text_opt(Path("/proc/meminfo"))
                    mm2 = parse_proc_meminfo(mi2) if mi2 else {}
                    ma2 = mm2.get("MemAvailable")
                    sw2 = max(0, mm2.get("SwapTotal", 0) - mm2.get("SwapFree", 0))
                    samples.append(
                        {
                            "ts_unix_ms": now_ms2,
                            "elapsed_secs": round(max(0.0, now_mono2 - start_mono), 3),
                            "pid": pid,
                            "alive": True,
                            "rss_bytes": rb2,
                            "rss_mib": round_opt(rb2 / MIB if rb2 is not None else None),
                            "hwm_bytes": hb2,
                            "hwm_mib": round_opt(hb2 / MIB if hb2 is not None else None),
                            "cgroup_mem_current_bytes": cg_c2,
                            "cgroup_mem_current_mib": round_opt(
                                cg_c2 / MIB if cg_c2 is not None else None
                            ),
                            "cgroup_mem_peak_bytes": cg_p2,
                            "cgroup_mem_peak_mib": round_opt(
                                cg_p2 / MIB if cg_p2 is not None else None
                            ),
                            "cpu_pct": None,
                            "host_cpu_pct": None,
                            "disk_read_bytes": None,
                            "disk_write_bytes": None,
                            "wal_bytes": wal2,
                            "db_bytes": db2,
                            "open_fds": count_open_fds(pid),
                            "mem_available_mib": round_opt(
                                ma2 / MIB if ma2 is not None else None
                            ),
                            "swap_used_mib": round(sw2 / MIB, 3),
                        }
                    )
                break

    ended_at_ms = int(time.time() * 1000)
    report: Dict[str, Any] = {
        "schema_version": 1,
        "mode": mode,
        "pid": pid,
        "container": container_name,
        "cgroup_path": str(cgroup_dir) if cgroup_dir else None,
        "data_dir": str(data_dir) if data_dir else None,
        "interval_ms": int(args.interval_ms),
        "started_at_ms": started_at_ms,
        "ended_at_ms": ended_at_ms,
        "summary": summarize_samples(samples),
        "samples": samples,
    }

    if args.out:
        write_json_atomic(Path(args.out), report)
    else:
        print(json.dumps(report, indent=2))
    return 0


def build_arg_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        description="Nookrel 1 Hz process & Docker cgroup v2 resource sampler."
    )
    p.add_argument("--pid", type=int, default=None, help="Target native process PID")
    p.add_argument(
        "--container",
        type=str,
        default=None,
        help="Target Docker container name or ID (auto-resolves PID and cgroup v2)",
    )
    p.add_argument(
        "--data-dir",
        type=str,
        default=None,
        help="Optional Nookrel data directory to track nookrel.db and nookrel.db-wal bytes",
    )
    p.add_argument(
        "--interval-ms",
        type=int,
        default=1000,
        help="Sampling interval in milliseconds (default: 1000 = 1 Hz)",
    )
    p.add_argument(
        "--duration-secs",
        type=float,
        default=None,
        help="Optional maximum sampling duration in seconds (default: until SIGTERM/SIGINT or exit)",
    )
    p.add_argument(
        "--ready-file",
        type=str,
        default=None,
        help="Optional file touched right after baseline sample #0 is recorded",
    )
    p.add_argument(
        "--out",
        type=str,
        default=None,
        help="Output JSON file path (prints to stdout if omitted)",
    )
    return p


def main(argv: Optional[List[str]] = None) -> int:
    parser = build_arg_parser()
    args = parser.parse_args(argv)
    return run_sampler(args)


if __name__ == "__main__":
    sys.exit(main())
