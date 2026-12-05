"""Run from a full checkout before planning a release and before each upload."""

import os
from pathlib import Path
import subprocess
import tomllib


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def verify():
    git("diff", "--exit-code", "--quiet", "HEAD", "--", "Cargo.toml")
    with Path("Cargo.toml").open("rb") as source:
        manifest = tomllib.load(source)
    version = manifest["package"]["version"]
    if version == {"workspace": True}:
        version = manifest["workspace"]["package"]["version"]
    if not isinstance(version, str) or not version:
        raise SystemExit("Missing release version")

    ref = f"refs/tags/v{version}"
    if os.environ["GITHUB_EVENT_NAME"] != "push" or os.environ["GITHUB_REF"] != ref:
        raise SystemExit(f"Publication requires a push of {ref}")

    # Explicit refspecs fail on deletion, even if an earlier check cached the refs.
    git("fetch", "--quiet", "--no-tags", "origin",
        "+refs/heads/main:refs/remotes/origin/main", f"+{ref}:refs/verify/release")
    head = git("rev-parse", "HEAD")
    tagged = git("rev-parse", "refs/verify/release^{commit}")
    if head != os.environ["GITHUB_SHA"] or tagged != head:
        raise SystemExit("The checkout, triggering commit and live tag must agree")
    if subprocess.run(["git", "merge-base", "--is-ancestor", head,
                       "refs/remotes/origin/main"]).returncode:
        raise SystemExit("Cannot verify the release commit is on main")
    print(f"Verified {ref} at {head} on main")


if __name__ == "__main__":
    verify()
