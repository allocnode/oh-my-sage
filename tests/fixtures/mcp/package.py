"""Independent MCP wire acceptance for a staged executable. Standard library only."""
import http.client
import json
import os
from pathlib import Path
import queue
import re
import subprocess
import sys
import tempfile
import threading


def source(file):
    return json.loads(Path(__file__).with_name(file).read_text(encoding="utf8"))


def check(exchange, version, build, mode, english=False):
    index = 0

    def rpc(method, params, notification=False):
        nonlocal index
        index += 1
        message = dict(jsonrpc="2.0", method=method, params=params)
        if not notification:
            message["id"] = index
        reply = exchange(message)
        if not notification:
            assert reply["jsonrpc"] == "2.0" and reply["id"] == index, reply
            return reply["result"]

    info = rpc("initialize", dict(protocolVersion=version, capabilities={},
                                  clientInfo=dict(name="offline-acceptance", version="1")))
    assert info["protocolVersion"] == version
    assert info["serverInfo"]["name"] == "oh-my-sage" and info["serverInfo"]["version"] == build
    rpc("notifications/initialized", {}, True)
    tools = rpc("tools/list", {})["tools"]
    shared = source("catalog.json")["tools"]
    native = source("native-catalog.json")["tools"]
    reference = {item["name"]: item for item in shared + native}
    assert len(shared) == 32 and len(native) == 15 and len(reference) == 47
    assert [item["name"] for item in tools] == list(reference)
    # Exercise all native input validators offline, including the preview-only
    # defaults. Unknown fields must never reach a live transport.
    for entry in native:
        rejected = rpc("tools/call", dict(name=entry["name"], arguments={"unexpectedField": True}))
        assert rejected.get("isError") is True, entry["name"]
    if english:
        # The English wire contract may only change natural-language labels.
        def strip_descriptions(value):
            if isinstance(value, list):
                return [strip_descriptions(item) for item in value]
            if isinstance(value, dict):
                return {k: strip_descriptions(v) for k, v in value.items() if k not in ("description", "title")}
            return value

        for item in tools:
            original = reference[item["name"]]
            assert item["title"] != original["title"] and item["description"] != original["description"]
            for key in ("name", "annotations", "inputSchema", "outputSchema"):
                assert strip_descriptions(item[key]) == strip_descriptions(original[key]), (item["name"], key)
            assert not re.search(r"[一-鿿]", json.dumps(item, ensure_ascii=False))
        invalid = rpc("tools/call", dict(name="mijia_validate_graph",
                                         arguments=dict(graph=dict(id="demo", nodes=[{}]))))
        errors = invalid["structuredContent"]["errors"]
        assert errors and all(issue["message"].isascii() for issue in errors)
        print(f"{mode} {version}: English tools and diagnostics accepted")
        return

    for item in tools:
        for key in ("title", "description", "annotations", "inputSchema", "outputSchema"):
            assert item[key] == reference[item["name"]][key], (item["name"], key)
    for pair in source("calls.json"):
        if pair["case"] in ("synthetic list", "conditional read of an empty graph"):
            continue
        result = rpc("tools/call", pair["request"]["params"])
        assert result == pair["response"]["result"], pair["case"]

    def call(tool, **args):
        reply = rpc("tools/call", dict(name="mijia_" + tool, arguments=args))
        assert not reply.get("isError"), reply
        return reply["structuredContent"]

    invalid = call("validate_graph", graph={"id": "demo", "nodes": [{}]})
    assert not invalid["valid"] and invalid["errorCount"] > 0
    draft = call("graph_draft_begin", name="Synthetic")["draftId"]
    node = dict(id="a", type="onLoad", cfg={}, inputs={}, outputs={"output": []}, props={})
    for expected in (1, 0):
        assert call("graph_draft_append", draftId=draft, nodes=[node])["appended"] == expected
    assert call("graph_draft_status", draftId=draft)["nodeCount"] == 1
    assert call("graph_draft_discard", draftId=draft)["discarded"]
    print(f"{mode} {version}: {len(tools)} tools, disconnected calls, validation and isolated drafts accepted")


def lines(stream):
    inbox = queue.Queue()

    def read():
        for line in stream:
            inbox.put(line)
        inbox.put(None)
    threading.Thread(target=read, daemon=True).start()
    return lambda: inbox.get(timeout=15)


def stdio(exe, env, version, build, english=False):
    with subprocess.Popen([exe], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        recv = lines(proc.stdout)

        def exchange(frame):
            proc.stdin.write(json.dumps(frame).encode() + b"\n")
            proc.stdin.flush()
            if "id" in frame:
                return json.loads(recv())
        try:
            check(exchange, version, build, "stdio", english)
            proc.stdin.close()
            assert proc.wait(timeout=10) == 0
        finally:
            if proc.poll() is None:
                proc.kill()


def http_session(port, version, build):
    headers = {"Accept": "application/json, text/event-stream", "Content-Type": "application/json"}

    def request(method, path, status, frame=None):
        client = http.client.HTTPConnection("127.0.0.1", port, timeout=15)
        try:
            client.request(method, path, None if frame is None else json.dumps(frame), headers)
            reply = client.getresponse()
            assert reply.status == status, (method, path, reply.status)
            if method == "HEAD" or status != 200:
                assert not reply.read()
                return
            if frame and frame["method"] == "initialize":
                session = reply.getheader("mcp-session-id")
                assert session
                headers.update({"Mcp-Session-Id": session, "MCP-Protocol-Version": version})
            if "text/event-stream" in reply.getheader("content-type", ""):
                for line in reply:
                    if line.startswith(b"data:") and line[5:].strip().startswith(b"{"):
                        data = json.loads(line[5:])
                        if data.get("id") == frame["id"]:
                            return data
                raise AssertionError("missing SSE reply")
            return json.loads(reply.read())
        finally:
            client.close()

    assert request("GET", "/healthz", 200) == {"ok": True, "connected": False}
    request("HEAD", "/healthz", 200)
    check(lambda frame: request("POST", "/mcp", 200 if "id" in frame else 202, frame), version, build, "http")
    request("DELETE", "/mcp", 202)


def main():
    if len(sys.argv) != 3 or not __debug__:
        sys.exit("usage: python -I package.py <binary> <version> (requires assertions)")
    exe, build = str(Path(sys.argv[1]).resolve(strict=True)), sys.argv[2]
    versions = ["2025-03-26", "2025-06-18"]
    with tempfile.TemporaryDirectory(prefix="mijia-accept-") as state:
        env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "TEMP", "TMP") if k in os.environ}
        env.update(OH_MY_SAGE_LANG="zh", MCP_HTTP_HOST="127.0.0.1", MCP_HTTP_PORT="0", OH_MY_SAGE_STATE_DIR=state)
        for version in versions:
            stdio(exe, env, version, build)
        english_env = dict(env, OH_MY_SAGE_LANG="en", LANG="zh_CN.UTF-8")
        stdio(exe, english_env, versions[-1], build, english=True)
        for settings, label in ((env, "默认使用 stdio"), (english_env, "Default: stdio")):
            text = subprocess.check_output([exe, "--help"], env=settings, timeout=10)
            assert label in text.decode("utf-8")
        with subprocess.Popen([exe, "--http"], env=env, stdin=subprocess.DEVNULL, stderr=subprocess.PIPE) as proc:
            try:
                first = lines(proc.stderr)()
                match = re.fullmatch(rb"mijia-geek-mcp listening on 127\.0\.0\.1:(\d+)/mcp", first.strip())
                assert match
                for version in versions:
                    http_session(int(match[1]), version, build)
            finally:
                proc.terminate()
                try:
                    code = proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    raise
                if os.name != "nt":
                    assert code == 0


if __name__ == "__main__":
    main()
