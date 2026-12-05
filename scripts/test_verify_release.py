"""Exercise the real release guard against disposable Git refs, without publishing."""

import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


GUARD = Path(__file__).with_name("verify_release.py").resolve()
TAG = "v1.2.3"


class ReleaseSource(unittest.TestCase):
    def git(self, *args):
        return subprocess.check_output(
            ["git", *args], cwd=self.repo, text=True, stderr=subprocess.PIPE
        ).strip()

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.repo = Path(tmp.name)
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.email", "test@example.invalid")
        self.git("config", "user.name", "Test")
        self.git("config", "commit.gpgsign", "false")
        self.git("config", "tag.gpgsign", "false")
        self.git("remote", "add", "origin", ".")
        self.manifest = self.repo / "Cargo.toml"
        self.manifest.write_text('[package]\nversion = "1.2.3"\n', encoding="utf8")
        self.git("add", "Cargo.toml")
        self.git("commit", "-qm", "release")
        self.git("tag", TAG)
        self.sha = self.git("rev-parse", "HEAD")

    def check(self, allowed, *, event="push", ref="refs/tags/" + TAG, sha=None):
        result = subprocess.run(
            [sys.executable, str(GUARD)], cwd=self.repo, capture_output=True, text=True,
            env=dict(os.environ, GITHUB_EVENT_NAME=event, GITHUB_REF=ref,
                     GITHUB_SHA=sha or self.sha),
        )
        self.assertEqual(result.returncode == 0, allowed, result.stdout + result.stderr)

    def test_lightweight_and_annotated_ancestor(self):
        self.check(True)
        self.git("tag", "-fa", TAG, "-m", "release")
        self.git("commit", "--allow-empty", "-qm", "later")
        self.git("checkout", "-q", "--detach", self.sha)
        self.check(True)

    def test_exact_event_ref_and_sha(self):
        self.check(False, event="workflow_dispatch")
        self.check(False, ref="refs/heads/" + TAG)
        self.git("tag", TAG + "0")
        self.check(False, ref="refs/tags/" + TAG + "0")
        self.check(False, sha="0" * 40)

    def test_retry_refreshes_both_refs(self):
        self.check(True)
        self.git("switch", "-qc", "topic")
        self.git("commit", "--allow-empty", "-qm", "unmerged")
        other = self.git("rev-parse", "HEAD")
        self.git("tag", "-f", TAG)
        self.check(False, sha=other)
        self.git("checkout", "-q", "--detach", self.sha)
        self.check(False)
        self.git("tag", "-d", TAG)
        self.check(False)

    def test_workspace_version_and_missing_main(self):
        self.manifest.write_text(
            '[package]\nversion.workspace = true\n[workspace.package]\nversion = "1.2.3"\n',
            encoding="utf8",
        )
        self.git("commit", "-qam", "inherit version")
        self.sha = self.git("rev-parse", "HEAD")
        self.git("tag", "-f", TAG)
        self.check(True)
        self.git("branch", "-m", "other")
        self.check(False)


if __name__ == "__main__":
    unittest.main()
