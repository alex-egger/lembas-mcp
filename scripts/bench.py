#!/usr/bin/env python3
"""Measure a lembas-machine binary: size, startup, memory, CPU per call, answer size.

Usage: python3 scripts/bench.py [path-to-binary]

Everything is read from /proc, the same way the server reads the machine. CPU comes
from /proc/<pid>/stat, which counts in clock ticks, so a tool that does less work than
one tick needs enough calls to be measured at all; the call counts below are chosen for
that. These are numbers from one machine and one run: use them to compare tools, not as
a specification.
"""

import json
import os
import subprocess
import sys
import time

DEFAULT_BINARY = "target/release/lembas-machine"

INITIALIZE = {
    "jsonrpc": "2.0",
    "id": 1,
    "method": "initialize",
    "params": {
        "protocolVersion": "2025-06-18",
        "capabilities": {},
        "clientInfo": {"name": "bench", "version": "0"},
    },
}

# tool, arguments, calls. The cheap tools need many calls to clear one clock tick.
WORKLOAD = [
    ("top_processes", {}, 50),
    ("memory", {}, 2000),
    ("load", {}, 2000),
    ("disk", {}, 2000),
    ("sockets", {}, 20),
    ("cpu_info", {}, 1000),
    ("batteries", {}, 1000),
    ("machine_info", {}, 2000),
    ("cpu_usage", {"window_ms": 50}, 20),
    ("pressure", {}, 1000),
    ("cgroup", {}, 1000),
    # PID 1 is the one process every Linux machine has, and its descriptors and block
    # layer figures are usually unreadable to a normal user, which is itself the answer.
    ("process", {"pid": 1}, 1000),
    # A subtree rather than the root: a walk of / usually hits the ceiling, and a bench
    # that spends five seconds a call measuring a truncation is not measuring anything.
    ("du", {"path": "/var"}, 3),
    ("health", {}, 200),
    # The six added on the diagnostics branch. `holders` reads every descriptor on the
    # machine and `changed` walks a tree, so both need few calls to be measured at all.
    ("context", {}, 1000),
    ("changed", {"path": "/etc"}, 20),
    ("holders", {"path": "/etc/hostname"}, 20),
    ("disk_io", {}, 1000),
    ("thermal", {}, 1000),
    ("netdev", {}, 1000),
]

TICK = os.sysconf("SC_CLK_TCK")


def cpu_seconds(pid):
    """utime + stime for one process, in seconds."""
    with open(f"/proc/{pid}/stat") as handle:
        line = handle.read()
    fields = line[line.rfind(")") + 1 :].split()
    # After the command name the fields are numbered from 3, so utime and stime, fields
    # 14 and 15, sit at index 11 and 12.
    return (int(fields[11]) + int(fields[12])) / TICK


def peak_rss_kb(pid):
    with open(f"/proc/{pid}/status") as handle:
        for line in handle:
            if line.startswith("VmHWM:"):
                return int(line.split()[1])
    return -1


def start(binary):
    began = time.perf_counter()
    proc = subprocess.Popen(
        [binary], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1
    )
    proc.stdin.write(json.dumps(INITIALIZE) + "\n")
    proc.stdin.flush()
    proc.stdout.readline()
    return proc, (time.perf_counter() - began) * 1000


def bench(binary, tool, arguments, calls):
    proc, startup_ms = start(binary)
    idle_kb = peak_rss_kb(proc.pid)
    cpu_before = cpu_seconds(proc.pid)
    began = time.perf_counter()
    request = (
        json.dumps(
            {
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {"name": tool, "arguments": arguments},
            }
        )
        + "\n"
    )
    answer_bytes = 0
    wire_bytes = 0
    for _ in range(calls):
        proc.stdin.write(request)
        proc.stdin.flush()
        line = proc.stdout.readline()
        if not line:
            raise SystemExit(f"{tool}: the server closed the connection")
        wire_bytes += len(line)
        structured = json.loads(line).get("result", {}).get("structuredContent")
        if structured is not None:
            answer_bytes += len(json.dumps(structured, separators=(",", ":")))
    wall = time.perf_counter() - began
    cpu = cpu_seconds(proc.pid) - cpu_before
    peak_kb = peak_rss_kb(proc.pid)
    proc.stdin.close()
    proc.wait(timeout=15)
    return {
        "tool": tool,
        "calls": calls,
        "startup_ms": startup_ms,
        "idle_kb": idle_kb,
        "peak_kb": peak_kb,
        "cpu_us": cpu / calls * 1e6,
        "wall_us": wall / calls * 1e6,
        "answer_bytes": answer_bytes // calls,
        "wire_bytes": wire_bytes // calls,
    }


def catalogue(binary):
    """The tool catalogue a host pays for before it calls anything.

    Every session is charged this once, so unlike the per-call figures below it does not
    depend on how often a tool is called. It is also the largest single cost the server
    has, which is why it is measured rather than assumed.
    """
    proc, _ = start(binary)
    proc.stdin.write(
        json.dumps({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}) + "\n"
    )
    proc.stdin.flush()
    line = proc.stdout.readline()
    proc.stdin.close()
    proc.wait(timeout=15)
    tools = json.loads(line)["result"]["tools"]
    return len(tools), len(json.dumps(tools, separators=(",", ":"))), len(line)


def main():
    binary = sys.argv[1] if len(sys.argv) > 1 else DEFAULT_BINARY
    if not os.path.exists(binary):
        raise SystemExit(f"{binary} does not exist; build it first")

    print(f"binary: {binary}")
    print(f"size:   {os.path.getsize(binary)} bytes")
    count, compact, wire = catalogue(binary)
    print(f"tools:  {count} listed, {compact} bytes as JSON, {wire} on the wire")
    print()

    header = "%-15s %6s %10s %12s %12s %8s %8s %9s %8s" % (
        "tool",
        "calls",
        "start_ms",
        "cpu_us/call",
        "wall_us/call",
        "idle_kb",
        "peak_kb",
        "answer_b",
        "wire_b",
    )
    print(header)
    print("-" * len(header))
    for tool, arguments, calls in WORKLOAD:
        row = bench(binary, tool, arguments, calls)
        print(
            "%-15s %6d %10.1f %12.1f %12.1f %8d %8d %9d %8d"
            % (
                row["tool"],
                row["calls"],
                row["startup_ms"],
                row["cpu_us"],
                row["wall_us"],
                row["idle_kb"],
                row["peak_kb"],
                row["answer_bytes"],
                row["wire_bytes"],
            )
        )

    print()
    print(
        f"CPU is utime+stime from /proc/<pid>/stat, counted in ticks of {1e6 / TICK:.0f} us,"
    )
    print("so a per-call figure only means something once the calls add up past one tick.")
    print("Wall time for cpu_usage includes the window it waits out on purpose.")


if __name__ == "__main__":
    main()
