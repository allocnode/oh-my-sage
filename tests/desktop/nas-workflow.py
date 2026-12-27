"""No Docker or network needed. Exercise the NAS acceptance harness with fake responses."""

import contextlib
import importlib.util
import io
import json
from pathlib import Path
import re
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
                return json.dumps({"application": "oh-my-sage", "version": VERSION, "passwordSet": bool(password)}) + "\n200"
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

    def test_credentials_are_not_passed_in_argv_or_stdout(self):
        self.simulate()

    def test_replay_after_restart_fails_and_cleans_up(self):
        with self.assertRaisesRegex(RuntimeError, "pairing code was reusable"):
            self.simulate(reopen=True)


if __name__ == "__main__":
    unittest.main()
