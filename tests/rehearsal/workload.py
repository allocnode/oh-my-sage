"""Compare two local stdio servers using only a synthetic gateway and disposable state."""
import json
import os
from pathlib import Path
import queue
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time

FLAGS = subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
N = 12
PHASES = ["create", "read", "patch", "reread", "scan", "delete"]


def frame(obj):
    return json.dumps(obj, ensure_ascii=False, separators=(",", ":")).encode("utf8")


def resident(pid):
    if os.name == "nt":
        cmd = ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
               f"(Get-Process -Id {pid}).PeakWorkingSet64"]
        return int(subprocess.check_output(cmd, creationflags=FLAGS, timeout=15))
    status = Path(f"/proc/{pid}/status")
    if status.exists():
        return 1024 * int(next(s for s in status.read_text().splitlines() if s.startswith("VmHWM:")).split()[1])
    return None


def graph(i, size):
    gid = str(i)
    nodes = []
    for j in range(size):
        nodes.append({"id": f"a{j}", "type": "onLoad", "cfg": {"name": "onLoad", "version": 1,
                      "pos": {"x": 400*j, "y": 0}}, "inputs": {}, "outputs": {"output": []}, "props": {}})
    return {"id": gid, "cfg": {"id": gid, "enable": True, "uiType": "graph",
            "userData": {"name": f"Demo {i}", "lastUpdateTime": 1}}, "nodes": nodes}


def run(label, command, root):
    local = root / label
    local.mkdir(mode=0o700)
    env = {k: os.environ[k] for k in ["SystemRoot", "WINDIR", "COMSPEC"] if k in os.environ}
    env.update(TEMP=str(local), TMP=str(local), TMPDIR=str(local), HOME=str(local),
               USERPROFILE=str(local), LOCALAPPDATA=str(local), OH_MY_SAGE_STATE_DIR=str(local / "state"),
               OH_MY_SAGE_LANG="zh", NO_PROXY="*")
    started = time.perf_counter_ns()
    proc = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            creationflags=FLAGS, cwd=local, env=env)
    inbox = queue.Queue()

    def collect():
        for line in proc.stdout:
            inbox.put(line)
        inbox.put(None)

    reader = threading.Thread(target=collect, daemon=True)
    reader.start()
    seq = 0
    stats = []

    def request(method, params):
        nonlocal seq
        seq += 1
        raw = frame({"jsonrpc": "2.0", "id": seq, "method": method, "params": params})
        t = time.perf_counter_ns()
        proc.stdin.write(raw + b"\n")
        proc.stdin.flush()
        line = inbox.get(timeout=15)
        ms = (time.perf_counter_ns() - t) / 1e6
        assert line, (label, "early exit", proc.poll())
        res = json.loads(line)
        assert res.get("id") == seq and "result" in res, res
        body = res["result"]
        assert not body.get("isError"), (label, method, params.get("name"), body.get("content"))
        if method == "tools/call":
            text_size = sum(len(c.get("text", "").encode("utf8")) for c in body["content"])
            stats.append((ms, len(raw), len(line.rstrip(b"\r\n")), text_size))
            return body["structuredContent"]
        return body

    def tool(method, **args):
        return request("tools/call", {"name": "mijia_" + method, "arguments": args})

    try:
        info = request("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                        "clientInfo": {"name": "offline-workload", "version": "1"}})
        assert info["protocolVersion"] == "2025-06-18"
        proc.stdin.write(b'{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
        assert len(request("tools/list", {})["tools"]) == {"Rust": 47, "TS": 32}[label]
        ready_ms = (time.perf_counter_ns() - started) / 1e6
        text = "a0 onLoad -> a1\n" + "\n".join(
            f"a{i} delay 1s" + (f" -> a{i+1}" if i < 12 else "") for i in range(1, 13))
        add = "\n".join(["var $R.count number 0", "b0 onLoad -> b1"] +
                        [f"b{i} delay 1s -> b{i+1}" for i in range(1, 5)] + ['b5 vset $R.count = "1"'])
        totals = []
        phases = []
        for iteration in range(N + 1):
            stats.clear()
            gid = tool("create_graph", name="Workflow", text=text)["graphId"]
            before = tool("get_graph", id=gid, format="text")
            assert before["nodeCount"] == 13
            tool("patch_graph", id=gid, baseHash=before["hash"], add=add, note=[{"set": "离线演练"}])
            after = tool("get_graph", id=gid, format="text")
            assert after["nodeCount"] == 20 and "离线演练" in after["text"], after
            result = tool("query_rules", variable="count")
            assert result["scanned"] == 40 and len(result["hits"]) == 1, result
            assert not result.get("unreadableGraphs")
            assert tool("delete_graph", id=gid, baseHash=after["hash"])["success"]
            assert len(stats) == len(PHASES)
            row = [sum(column) for column in zip(*stats)]
            if iteration == 0:
                cold = row[0]
            else:
                totals.append(row)
                phases.append([entry[0] for entry in stats])
        peak = resident(proc.pid)
        proc.stdin.close()
        assert proc.wait(timeout=10) == 0
        return dict(label=label, calls=len(stats), samples=N, ready_ms=round(ready_ms, 3), cold_ms=round(cold, 3),
                    median_ms=round(statistics.median(r[0] for r in totals), 3),
                    phase_median_ms=dict(zip(PHASES, [round(statistics.median(col), 3) for col in zip(*phases)])),
                    request_bytes=statistics.median(r[1] for r in totals),
                    response_bytes=statistics.median(r[2] for r in totals),
                    text_bytes=statistics.median(r[3] for r in totals),
                    peak_rss_bytes=peak, timings_ms=[round(r[0], 3) for r in totals])
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=5)
        reader.join(timeout=5)


if __name__ == "__main__":
    if len(sys.argv) not in (2, 3) or not __debug__:
        sys.exit("usage: python workload.py [compiled TS root] <Rust offline_workload executable> (enable assertions)")
    with tempfile.TemporaryDirectory(prefix="mijia-workload-") as tmp:
        root = Path(tmp)
        source = root / "graphs.json"
        source.write_bytes(frame([graph(i, 20 if i < 39 else 15) for i in range(1, 40)]))
        ts = [shutil.which("node"), str(Path(__file__).with_name("ts-workload.mjs").resolve()),
              str(Path(sys.argv[1]).resolve()), str(source)]
        rust = [str(Path(sys.argv[-1]).resolve()), str(source)]
        commands = [("Rust", rust)]
        if len(sys.argv) == 3:
            commands.insert(0, ("TS", ts))
        for name, command in commands:
            print(json.dumps(run(name, command, root)), flush=True)
