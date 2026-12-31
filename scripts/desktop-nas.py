"""Test the actual desktop Compose settings in an isolated native image."""

import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time
import tomllib
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[1]
DEPLOY = ROOT / "deploy" / "desktop"
IMAGE = "ghcr.io/allocnode/oh-my-sage"


def check(condition, message):
    if not condition:
        raise RuntimeError(message)


def template(image, code, project):
    version = json.loads((ROOT / "package.json").read_text("utf-8"))["version"]
    rust = tomllib.loads((ROOT / "Cargo.toml").read_text("utf-8"))
    check(rust["workspace"]["package"]["version"] == version, "Rust version mismatch")
    check(image == f"{IMAGE}:{version}", "unexpected image tag")
    check(f"image='{image}'" in (DEPLOY / "probe.sh").read_text("utf-8"), "SSH image mismatch")
    data = (DEPLOY / "compose.yml").read_text("utf-8")
    rendered = (data.replace("@HOST@", "10.0.0.2").replace("@PORT@", "13790")
                .replace("@PAIR@", code).replace("@PROJECT@", project))
    check("@" not in rendered and f"image: {image}" in rendered, "invalid deployment template")
    return version, rendered


def docker(*args, data="", env=None, required=True):
    # Never echo Compose output, HTTP bodies or a bearer credential on failure.
    proc = subprocess.run(
        ["docker", *args], input=data, text=True, capture_output=True, timeout=50,
        env=None if env is None else {**os.environ, **env}, check=False,
    )
    if required:
        check(proc.returncode == 0, f"docker {args[0]} failed")
    return proc.stdout.strip() if proc.returncode == 0 else ""


def request(container, op, *, code=None, token=None, password=None):
    body = {"op": op}
    if password is not None:
        body["password"] = password
    if code:
        body["code"] = code
    # Feed both the request and the optional header to curl over stdin. No
    # credentials in subprocess arguments, shell tracing or runner output.
    config = 'header = "Content-Type: application/json"\n'
    if token:
        check(re.fullmatch(r"[0-9a-f-]{36}", token), "unexpected credential format")
        config += f'header = "Authorization: Bearer {token}"\n'
    config += f"data = {json.dumps(json.dumps(body))}\n"
    raw = docker("exec", "-i", container, "curl", "-q", "--noproxy", "*",
                 "--silent", "--max-time", "4", "--config", "-", "--write-out",
                 "\\n%{http_code}", "http://127.0.0.1:3790/desktop/v1",
                 data=config, required=False)
    content, _, status = raw.rpartition("\n")
    return int(status or 0), json.loads(content) if status == "200" else {}


def ready(container, version, password_set=False):
    for _ in range(30):
        status, body = request(container, "hello")
        if status == 200:
            check(body.get("application") == "oh-my-sage", "wrong application")
            check(body.get("version") == version, "wrong version")
            check(body.get("passwordSet") is password_set, "wrong password state")
            check(body.get("mobileScenes") is True, "missing mobile automation support")
            check(set(body) == {"application", "version", "passwordSet", "mobileScenes"}, "unexpected public fields")
            return
        time.sleep(1)
    raise RuntimeError("desktop setup endpoint unavailable")


def smoke(image, arch):
    check(arch in ("amd64", "arm64"), "unknown architecture")
    code, project = str(uuid4()), "oms-" + uuid4().hex[:16]
    version, rendered = template(image, code, project)
    platform = docker("image", "inspect", "--format", "{{.Os}}/{{.Architecture}}", image)
    check(platform == f"linux/{arch}", "wrong image architecture")
    output = docker("compose", "-p", project, "-f", "-", "config", "--format", "json", data=rendered)
    service = json.loads(output)["services"][project]
    check(service["image"] == image, "wrong Compose image")
    env = service["environment"]
    check(env.get("OH_MY_SAGE_PAIR_CODE") == code, "pairing disabled")
    check("GATEWAY_URL" not in env and "MCP_AUTH_TOKEN" not in env, "unexpected private config")
    mounts = [v["target"] for v in service["volumes"] if v["type"] == "volume"]
    check(sorted(mounts) == ["/data/account", "/var/lib/mijia-geek-mcp"], "wrong data volumes")
    args = ["run", "-d", "--network", "none", "--pull", "never"]
    for mount in mounts:
        args.extend(["--volume", mount])
    for key in env:
        args.extend(["--env", key])
    container = docker(*args, image, env=env)
    check(re.fullmatch(r"[0-9a-f]{64}", container), "expected a new container")
    try:
        ready(container, version)
        check(request(container, "status")[0] == 401, "unauthorized setup accepted")
        check(request(container, "pair", code=str(uuid4()))[0] == 401, "invalid code accepted")
        password = str(uuid4())
        status, body = request(container, "pair_password", code=code, password=password)
        token = body.get("token")
        check(status == 200 and token and token != code, "initial pairing failed")
        check(request(container, "set_password", password=password)[0] == 401, "anonymous setup accepted")
        check(request(container, "set_password", token=token, password=password)[0] == 200, "setup failed")
        for step in ("fresh", "restart"):
            if step == "restart":
                docker("restart", "--time", "5", container)
                ready(container, version, password_set=True)
            check(request(container, "pair", code=code)[0] == 401, "pairing code was reusable")
            check(request(container, "password", password=str(uuid4()))[0] == 401, "wrong password accepted")
            status, auth = request(container, "password", password=password)
            check(status == 200 and auth.get("token") == token, "password login failed")
            status, body = request(container, "status", token=token)
            check(status == 200 and body.get("status") == "idle", "expected an unbound service")
    finally:
        docker("rm", "--force", "--volumes", container)
    print(f"linux/{arch}: hello, isolated pairing, password login, replay rejection and restart passed")


if __name__ == "__main__":
    smoke(*sys.argv[1:])
