"""Validate the native workspace using cargo metadata --locked --no-deps."""
import json
import sys

allowed = {
    "mijia-rules": set(),
    "mijia-service": {"mijia-rules"},
    "mijia-gateway": {"mijia-service"},
    "mijia-state": {"mijia-service", "mijia-rules"},
    "mijia-mcp": {"mijia-service", "mijia-rules"},
    "mijia-geek-mcp": {"mijia-service", "mijia-state", "mijia-mcp", "mijia-gateway"},
}
data = json.load(sys.stdin.buffer)
packages = {p["name"]: p for p in data["packages"]}
if set(packages) != set(allowed) or len(data["workspace_members"]) != len(allowed):
    sys.exit("unexpected workspace members")
for name, pkg in packages.items():
    deps = {d["name"] for d in pkg["dependencies"]}
    if pkg["publish"] != [] or (deps & set(allowed)) - allowed[name]:
        sys.exit("check publication and dependency boundaries of " + name)
    if name == "mijia-rules" and deps != {"serde", "serde_json", "ryu-js", "sha2", "thiserror"}:
        sys.exit("review domain dependencies")
print(packages["mijia-geek-mcp"]["version"])
