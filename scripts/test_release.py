"""Offline checks for the release decision, including the historical tag."""
import io
import os
from pathlib import Path
import unittest
from unittest.mock import patch

import release


class ReleaseTests(unittest.TestCase):
    archive = ("original", "b9cdce7cd523e0206fb3da888468975ed48d3d605cb8f422558c0a0d1eb0e646")
    existing = b'{"id":465553365,"draft":false}'

    def plan(self, version, published, existing, changed=False):
        manifest = f'[package]\nname="rs-geoip"\nversion="{version}"\n'
        with (
            patch.dict(os.environ, GITHUB_REF=f"refs/tags/v{version}", GITHUB_REPOSITORY="codixor/rs-geoip"),
            patch.object(Path, "open", return_value=io.BytesIO(manifest.encode())),
            patch.object(release, "registry_commit", return_value=published),
            patch.object(release, "fetch", return_value=existing),
            patch.object(release.subprocess, "check_output", return_value="head"),
            patch.object(release.subprocess, "run") as run,
        ):
            def git(args, **kwargs):
                return release.subprocess.CompletedProcess(args, int(changed and args[1] == "diff"), "head")
            run.side_effect = git
            return release.inspect()

    def test_historical_tag_only_verifies(self):
        result = self.plan("0.5.0", self.archive, self.existing)
        for field in ("publish", "create_release", "required"):
            self.assertEqual(result[field], "false")

    def test_historical_tag_requires_both_original_releases_and_source(self):
        for archive, existing, changed in [
            (None, self.existing, False),
            (("original", "wrong"), self.existing, False),
            (self.archive, None, False),
            (self.archive, b'{"id":1,"draft":false}', False),
            (self.archive, self.existing, True),
        ]:
            with self.assertRaises(SystemExit):
                self.plan("0.5.0", archive, existing, changed)

    def test_other_versions_still_require_exact_commit(self):
        with self.assertRaises(SystemExit):
            self.plan("0.5.1", self.archive, self.existing)
        self.assertEqual(self.plan("0.5.1", None, None)["publish"], "true")
        self.assertEqual(self.plan("0.5.1", ("head", "hash"), self.existing)["required"], "false")
