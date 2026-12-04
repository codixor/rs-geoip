"""Inspect the public registry and GitHub before publishing the checked-out crate."""
import hashlib
import io
import json
import os
import re
from pathlib import Path
import subprocess
import tarfile
import tomllib
from urllib.error import HTTPError
from urllib.request import Request, urlopen


def fetch(url, *, missing_ok=False, token=None):
    request = Request(url, headers={"User-Agent": "codixor-rs-geoip-release", "Cache-Control": "no-cache"})
    if token:
        request.add_header("Authorization", f"Bearer {token}")
    try:
        with urlopen(request, timeout=30) as response:
            return response.read()
    except HTTPError as error:
        if missing_ok and error.code == 404:
            return None
        raise


def registry_commit(name, version):
    metadata = fetch(f"https://crates.io/api/v1/crates/{name}/{version}", missing_ok=True)
    if metadata is None:
        return None
    published = json.loads(metadata)["version"]
    if published["yanked"]:
        raise SystemExit(f"{name} {version} has been yanked")
    archive = fetch(f"https://static.crates.io/crates/{name}/{name}-{version}.crate")
    if hashlib.sha256(archive).hexdigest() != published["checksum"]:
        raise SystemExit("Registry archive checksum mismatch")
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as crate:
        with crate.extractfile(f"{name}-{version}/.cargo_vcs_info.json") as info:
            git = json.load(info)["git"]
    if git.get("dirty"):
        raise SystemExit("Registry archive was built from a modified working tree")
    if not re.fullmatch(r"[0-9a-f]{40}", git["sha1"]):
        raise SystemExit("Registry archive has an invalid Git commit")
    return git["sha1"], published["checksum"]


def verify_archived_release(published, release, head):
    """The 0.5.0 tag was reconstructed after publication. Never republish it."""
    checksum = "b9cdce7cd523e0206fb3da888468975ed48d3d605cb8f422558c0a0d1eb0e646"
    if published is None or published[1] != checksum:
        raise SystemExit("Expected the original immutable rs-geoip 0.5.0 archive")
    if release is None or json.loads(release).get("id") != 465553365:
        raise SystemExit("Expected the original GitHub v0.5.0 release")
    # This tree was compared against the registry archive. All packaged inputs
    # except the README match. Only the verification scripts may differ here.
    baseline = "bf906dc770c331a190d06ec2b0eedac7d77f0702"
    result = subprocess.run([
        "git", "diff", "--quiet", baseline, head, "--", ".",
        ":(exclude)scripts/release.py", ":(exclude)scripts/test_release.py",
    ])
    if result.returncode:
        raise SystemExit("The historical release source differs from the verified tree")


def inspect():
    with Path("Cargo.toml").open("rb") as manifest:
        package = tomllib.load(manifest)["package"]
    name, version = package["name"], package["version"]
    tag = f"v{version}"
    if os.environ["GITHUB_REF"] != f"refs/tags/{tag}":
        raise SystemExit(f"Push the tag matching Cargo.toml ({tag}) to release")

    head = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    existing = subprocess.run(
        ["git", "rev-parse", "--verify", "--quiet", f"refs/tags/{tag}^{{commit}}"],
        capture_output=True, text=True,
    )
    if existing.returncode != 0 or existing.stdout.strip() != head:
        raise SystemExit(f"Tag {tag} must exist and point to the checked-out commit {head}")

    published = registry_commit(name, version)

    repo = os.environ["GITHUB_REPOSITORY"]
    release = fetch(f"https://api.github.com/repos/{repo}/releases/tags/{tag}",
                    missing_ok=True, token=os.environ.get("GH_TOKEN"))
    if release is not None and json.loads(release)["draft"]:
        raise SystemExit(f"An existing draft release needs review: {tag}")
    if (name, version) == ("rs-geoip", "0.5.0"):
        verify_archived_release(published, release, head)
    elif published is not None and published[0] != head:
        raise SystemExit(f"Published {name} {version} came from {published[0]}, but {tag} points to {head}")
    return {
        "version": version,
        "publish": str(published is None).lower(),
        "create_release": str(release is None).lower(),
        "required": str(published is None or release is None).lower(),
    }


if __name__ == "__main__":
    with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as output:
        for key, value in inspect().items():
            print(f"{key}={value}", file=output)
