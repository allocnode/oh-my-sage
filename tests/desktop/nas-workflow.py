"""No Docker or network needed. Exercise the NAS acceptance harness with fake responses."""

import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("desktop_nas", ROOT / "scripts/desktop-nas.py")
NAS = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(NAS)
VERSION = json.loads((ROOT / "package.json").read_text("utf-8"))["version"]
IMAGE = NAS.IMAGE + ":" + VERSION


class NasTests(unittest.TestCase):
    def test_only_a_release_can_publish_a_matching_version(self):
        workflow = (ROOT / ".github/workflows/desktop-nas.yml").read_text("utf-8")
        release = (ROOT / ".github/workflows/release.yml").read_text("utf-8")
        for guard in ("github.repository == 'allocnode/oh-my-sage'",
                      "refs/heads/preview/0.8.0-desktop", "contains(github.event.head_commit.message, '[nas-build]')",
                      "actions/upload-artifact@", "ubuntu-24.04-arm", "docker build --target native",
                      'test "$GITHUB_REF_NAME" = "v$version"', f"IMAGE: {NAS.IMAGE}"):
            self.assertIn(guard, workflow)
        self.assertNotRegex(workflow, r":latest|refs/heads/main|gh release|npm publish|packages: write|contents: write")
        self.assertEqual(release.count("packages: write"), 1)
        publish = release.split("\n  publish-nas:", 1)[1].split("\n  publish:", 1)[0]
        for guard in ("needs: [package, desktop, nas]", "github.ref_type == 'tag'",
                      "!contains(github.ref_name, '-')", "inputs.publish", "packages: write",
                      "actions/download-artifact@", "sha256sum --check", "needs.nas.outputs.version",
                      f"IMAGE: {NAS.IMAGE}"):
            self.assertIn(guard, publish)
        self.assertNotIn(":latest", publish)
        with self.assertRaisesRegex(RuntimeError, "unexpected image"):
            NAS.template(NAS.IMAGE + ":latest", "", "")

    def simulate(self, reopen=False):
        token = str(uuid4())
        code = None
        password = None
        paired = False
        stopped = False
        restarted = False
        container = "f" * 64

        def fake(*args, data="", env=None, required=True):
            nonlocal code, paired, stopped, restarted, password
            argv = " ".join(args)
            self.assertNotIn(token, argv)
            if password:
                self.assertNotIn(password, argv)
            if code:
                self.assertNotIn(code, argv)
            if args[0] == "image":
                return "linux/arm64"
            if args[0] == "compose":
                project = args[2]
                code = re.search(r'OH_MY_SAGE_PAIR_CODE: "(.*?)"', data)[1]
                self.assertIn(f'"{project}":', data)
                self.assertNotIn("MCP_AUTH_TOKEN", data)
                self.assertIn("10.0.0.2:13790:3790", data)
                return json.dumps({"services": {project: {
                    "image": IMAGE, "environment": {"OH_MY_SAGE_PAIR_CODE": code},
                    "volumes": [{"type": "volume", "target": p}
                                for p in ["/data/account", "/var/lib/mijia-geek-mcp"]],
                }}})
            if args[0] == "run":
                self.assertEqual(env["OH_MY_SAGE_PAIR_CODE"], code)
                self.assertIn("--network none", argv)
                self.assertIn("--pull never", argv)
                return container
            if args[0] == "restart":
                self.assertEqual(args[-1], container)
                restarted = True
                return container
            if args[0] == "rm":
                self.assertEqual(args, ("rm", "--force", "--volumes", container))
                stopped = True
                return container
            self.assertEqual(args[0:3], ("exec", "-i", container))
            request = json.loads(json.loads(data.split("data = ", 1)[1]))
            op = request["op"]
            if op == "hello":
                return json.dumps({"application": "oh-my-sage", "version": VERSION, "passwordSet": bool(password), "mobileScenes": True}) + "\n200"
            if op == "set_password":
                if "Bearer " + token not in data:
                    return "401"
                password = request["password"]
                return '{"status":"ok"}\n200'
            if op == "password":
                if request["password"] == password:
                    return json.dumps({"token": token}) + "\n200"
                return "401"
            if op == "status":
                return '{"status":"idle"}\n200' if "Bearer " + token in data else "401"
            self.assertIn(op, ("pair", "pair_password"))
            if request["code"] == code and (not paired or (restarted and reopen)):
                if op == "pair_password":
                    password = request["password"]
                paired = True
                return json.dumps({"token": token}) + "\n200"
            return "401"

        output = io.StringIO()
        try:
            with patch.object(NAS, "docker", fake), contextlib.redirect_stdout(output):
                NAS.smoke(IMAGE, "arm64")
        finally:
            self.assertTrue(paired and restarted and stopped)
            self.assertNotIn(code, output.getvalue())
            self.assertNotIn(token, output.getvalue())
            if password:
                self.assertNotIn(password, output.getvalue())

    def test_setup_reports_mobile_automation_support_and_no_private_fields(self):
        hello = {"application": "oh-my-sage", "version": VERSION, "passwordSet": False}
        for extra, error in [({}, "missing mobile"), ({"mobileScenes": False}, "missing mobile"),
                             ({"mobileScenes": True, "token": "fixture"}, "unexpected public fields")]:
            with self.subTest(extra=extra), patch.object(NAS, "request", return_value=(200, hello | extra)):
                with self.assertRaisesRegex(RuntimeError, error):
                    NAS.ready("test", VERSION)

    def test_credentials_are_not_passed_in_argv_or_stdout(self):
        self.simulate()

    def test_replay_after_restart_fails_and_cleans_up(self):
        with self.assertRaisesRegex(RuntimeError, "pairing code was reusable"):
            self.simulate(reopen=True)


def posix_shell():
    if os.name == "nt" and (git := shutil.which("git")):
        git_sh = Path(git).parents[1] / "bin/sh.exe"
        if git_sh.is_file():
            return str(git_sh)
    return shutil.which("sh")


@unittest.skipUnless(posix_shell(), "requires a POSIX shell")
class ProbeTests(unittest.TestCase):
    project = "oms-0123456789abcdef"
    legacy = "0123456789ab|oh-my-sage-mcp|mijia-geek-mcp:1.2.3-local|oh-my-sage-mcp"
    wizard = f"abcdef012345|nas-1|{IMAGE}|{project}"

    # A shell function shadows Docker, including inside command substitutions.
    docker = r"""
HOME=$PWD
PATH=/usr/bin:/bin
exec 3>&2
docker() {
  case "$1 $2" in
    'context show') echo default ;;
    'context inspect') echo unix:///run/mock.sock ;;
    'version --format') case "$3" in *Version*) echo 26.1.0 ;; *) echo linux/amd64 ;; esac ;;
    'compose version'|'image inspect') : ;;
    'ps --format')
      case "$3" in *Ports*) echo "$PUBLISHED" ;; *) printf '%s\n' "$ROWS" ;; esac ;;
    'inspect --format')
      case "$3" in
        *HostPort*)
          if [ "$4" = 0123456789ab ]; then
            case "$3" in *NetworkMode*MCP_HTTP_PORT*) echo 3790 ;; *) return 1 ;; esac
          else echo 13790; fi ;;
        *Config.Image*) echo "$CURRENT_IMAGE" ;;
        *config_files*) echo "$PROJECT|$HOME/$PROJECT/compose.yml" ;;
        *'len .Mounts'*) echo 2 ;;
        *'range .Mounts'*)
          echo "${PROJECT}_$PROJECT-state /var/lib/mijia-geek-mcp"
          echo "${PROJECT}_$PROJECT-account /data/account" ;;
        *HostIp*) echo 10.0.0.2 ;;
        *) echo "Unexpected inspect: $3" >&3; return 1 ;;
      esac ;;
    *) echo "Unexpected Docker command: $1 $2" >&3; return 1 ;;
  esac
}
"""

    def probe(self, rows, *, blocked=None, change="", published=""):
        code = str(uuid4())
        template = (NAS.DEPLOY / "compose.yml").read_text("utf-8").rstrip()
        script = (NAS.DEPLOY / "probe.sh").read_text("utf-8")
        script = script.replace("@SAGE_TEMPLATE@", template).replace("/proc/net/tcp", "$HOME/tcp")
        if blocked:
            script += (NAS.DEPLOY / "install.sh").read_text("utf-8").replace(
                "@PROJECT@", "oms-bbbbbbbbbbbbbbbb").replace("@PORT@", "13790")
        with tempfile.TemporaryDirectory() as home:
            for name in ("tcp", "tcp6"):
                (Path(home) / name).touch()
            if self.project in rows:
                folder = Path(home) / self.project
                folder.mkdir()
                _, yaml = NAS.template(IMAGE, code, self.project)
                yaml = yaml.replace(IMAGE, rows.split("|")[2])
                (folder / "compose.yml").write_bytes((yaml + change).encode())
            result = subprocess.run(
                [posix_shell(), "-s"], cwd=home, input=(self.docker + script).encode(),
                env={**os.environ, "PROJECT": self.project, "ROWS": rows, "PUBLISHED": published,
                     "CURRENT_IMAGE": rows.split("|")[2]},
                capture_output=True, timeout=10, check=False,
            )
            self.assertFalse((Path(home) / "oms-bbbbbbbbbbbbbbbb").exists())
        self.assertNotIn(code.encode(), result.stdout + result.stderr)
        self.assertEqual(result.stderr, b"")
        lines = result.stdout.decode().splitlines()
        self.assertEqual(result.returncode, 1 if blocked else 0, lines)
        if blocked:
            self.assertEqual(lines[-1], "SAGE_ERROR " + blocked)
        return lines

    def test_custom_host_network_prevents_a_second_install(self):
        lines = self.probe(self.legacy, blocked="nas_existing")
        self.assertIn("SAGE_INSTANCE custom 1.2.3-local 0123456789ab", lines)
        self.assertIn("SAGE_PROBE amd64 plugin 26.1.0 1 3790", lines)

    def test_mapped_port_and_original_template(self):
        lines = self.probe(self.wizard)
        self.assertIn(f"SAGE_EXISTING {self.project}", lines)
        self.assertIn(f"SAGE_INSTANCE managed {VERSION} abcdef012345", lines)
        self.assertIn("SAGE_PROBE amd64 plugin 26.1.0 1 13790", lines)

    def test_running_version_is_distinct_from_the_cached_target(self):
        lines = self.probe(self.wizard.replace(VERSION, "0.8.0-preview.5"))
        self.assertIn("SAGE_INSTANCE managed 0.8.0-preview.5 abcdef012345", lines)

    def test_edited_project_is_not_overwritten(self):
        lines = self.probe(self.wizard, change="networks: {}\n")
        self.assertIn(f"SAGE_INSTANCE external {VERSION} abcdef012345", lines)

    def test_ambiguous_inventory_prevents_install(self):
        self.probe(self.wizard + "\n" + self.legacy, blocked="nas_ambiguous")

    def test_unrelated_service_does_not_look_like_an_existing_install(self):
        lines = self.probe("aaaabbbbcccc|other|other:1.0.0|other", published="0.0.0.0:3790->80/tcp")
        self.assertIn("SAGE_PROBE amd64 plugin 26.1.0 1 13790", lines)
        self.assertFalse(any(line.startswith("SAGE_EXISTING") for line in lines))


if __name__ == "__main__":
    unittest.main()
