"""Build/release control for the daily city-source check. Data URLs are fixed here."""
import argparse
import base64
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
from urllib.error import HTTPError
from urllib.request import Request, urlopen

REPO = "codixor/rs-geoip"
API = "https://api.github.com/repos/" + REPO
UPSTREAM = "https://api.github.com/repos/sapics/ip-location-db/releases/tags/latest"
FEEDS = "https://github.com/sapics/ip-location-db/releases/download/latest/"
GEONAMES = "https://download.geonames.org/export/dump/cities500.zip"
BOUNDARY = "https://github.com/evansiroky/timezone-boundary-builder/releases/download/2026f/timezones-with-oceans.geojson.zip"
ZONETAB = "https://raw.githubusercontent.com/eggert/tz/2026f/zone.tab"
BOUNDARY_HASH = "838b3c9161e09ee944edb64cc4d9e4d2eb3ad0a3ec3d8d6a1520a5f8f6e21ac9"
ZONETAB_HASH = "e2e8e31c4e10f44576c79345e76060591dbb3eef6ce14e006afc8a373caa9593"
STATE_BRANCH = "geoip-data-state"
STATE_FILE = "/contents/city-refresh-state.json"
BIN = "ip-city-packed-paged.bin"
ARCHIVE = BIN + ".zst"
CAP = 30_000_000
MANIFEST = "city-pack-manifest.json"
NOTICE = Path(__file__).with_name("DATA-NOTICE.txt")
FAMILIES = ("ipv4", "ipv6")


def github(path, *, method="GET", body=None, missing_ok=False):
    headers = {"User-Agent": "rs-geoip-refresh", "Accept": "application/vnd.github+json"}
    if token := os.environ.get("GH_TOKEN"):
        headers["Authorization"] = "Bearer " + token
    data = None if body is None else json.dumps(body).encode()
    req = Request(API + path, method=method, headers=headers, data=data)
    try:
        with urlopen(req, timeout=45) as response:
            return json.load(response)
    except HTTPError as exc:
        if missing_ok and exc.code == 404:
            return None
        raise


def current_inputs():
    with urlopen(Request(UPSTREAM, headers={"User-Agent": "rs-geoip-refresh"}), timeout=45) as response:
        assets = json.load(response)["assets"]
    result = {}
    for family in FAMILIES:
        name = f"dbip-city-{family}.csv.gz"
        matches = [a for a in assets if a["name"] == name and a["state"] == "uploaded"]
        if len(matches) != 1 or not re.fullmatch(r"sha256:[a-f0-9]{64}", matches[0].get("digest") or ""):
            raise ValueError(f"missing or invalid metadata for {name}")
        result[family] = matches[0]["digest"][7:]
    return result


def receipt():
    obj = github(STATE_FILE + "?ref=" + STATE_BRANCH, missing_ok=True)
    return (json.loads(base64.b64decode(obj["content"])), obj["sha"]) if obj else ({}, None)


def store_receipt(record, previous_sha):
    obj = {"message": "Record city data refresh", "branch": STATE_BRANCH,
           "content": base64.b64encode((json.dumps(record, indent=2) + "\n").encode()).decode()}
    if previous_sha:
        obj["sha"] = previous_sha
    elif not github("/git/ref/heads/" + STATE_BRANCH, missing_ok=True):
        github("/git/refs", method="POST", body={"ref": "refs/heads/" + STATE_BRANCH, "sha": os.environ["GITHUB_SHA"]})
    github(STATE_FILE, method="PUT", body=obj)


def checked_inputs():
    pair = {f: os.environ[f.upper()] for f in FAMILIES}
    if not all(re.fullmatch("[a-f0-9]{64}", value) for value in pair.values()):
        raise ValueError("invalid source digest")
    return pair


def needs_build(pair):
    previous, _ = receipt()
    return previous.get("inputs") != pair and current_inputs() == pair


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def download(work, name, url, expected=None):
    path = work / name
    req = Request(url, headers={"User-Agent": "rs-geoip-refresh"})
    with urlopen(req, timeout=120) as response, path.open("xb") as out:
        shutil.copyfileobj(response, out, 1024 * 1024)
        modified = response.headers.get("Last-Modified")
    actual = digest(path)
    if expected is not None and actual != expected:
        raise ValueError(f"source changed or corrupted: {name}")
    return {"file": name, "url": url, "sha256": actual, "bytes": path.stat().st_size, "last_modified": modified}


def fetch(work, pair):
    work.mkdir(parents=True, exist_ok=True)
    sources = []
    for family, expected in pair.items():
        name = f"dbip-city-{family}.csv.gz"
        sources.append(download(work, name, FEEDS + name, expected))
    sources.extend([download(work, "cities500.zip", GEONAMES),
                    download(work, "timezones-with-oceans.geojson.zip", BOUNDARY, BOUNDARY_HASH),
                    download(work, "zone.tab", ZONETAB, ZONETAB_HASH)])
    (work / "sources.json").write_text(json.dumps(sources, indent=2))


def verify_feed_counts(log):
    stats = [json.loads(line) for line in log.read_text().splitlines()]
    if len(stats) != 2 or any(s["rows"] <= 0 or s["rows"] != s["emitted"] or s["missing_coordinates"] for s in stats):
        raise ValueError("incomplete IPv4 or IPv6 source conversion")


def prepare_assets(work, pair):
    out = work / "out"
    stats = json.loads((work / "counts.json").read_text())
    boundaries = json.loads((work / "boundary-report.json").read_text(encoding="utf-8"))
    if boundaries["exceptions"] or not all(stats[k] > 0 for k in ["cities", "ipv4_ranges", "ipv6_ranges", "time_zones"]):
        raise ValueError("city coverage verification failed")
    (out / "zone-decisions.json").write_text(json.dumps(boundaries["overlaps"], indent=2), encoding="utf-8")
    shutil.copyfile(NOTICE, out / NOTICE.name)
    files = [out / n for n in (BIN, ARCHIVE, "zone-changes.tsv.gz", "zone-decisions.json", NOTICE.name)]
    artifacts = {p.name: {"sha256": digest(p), "bytes": p.stat().st_size} for p in files}
    manifest = {"inputs": pair, "sources": json.loads((work / "sources.json").read_text()),
                "format": "IP62", "verification": stats, "artifacts": artifacts,
                "generated_utc": datetime.now(timezone.utc).isoformat()}
    (out / MANIFEST).write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    (out / "SHA256SUMS").write_text("".join(f'{v["sha256"]}  {k}\n' for k,v in artifacts.items()) +
                                    f"{digest(out / MANIFEST)}  {MANIFEST}\n", encoding="ascii")
    return manifest


def decision(manifest, previous):
    files = manifest["artifacts"]
    if files[ARCHIVE]["bytes"] >= CAP:
        return "oversize"
    if files[BIN]["sha256"] == previous.get("bin_sha256"):
        return "identical"
    return "published"


def release(tag, out, manifest):
    def gh(*args):
        subprocess.run(["gh", "release", *args, "--repo", REPO], check=True)

    existing = github("/releases/tags/" + tag, missing_ok=True)
    if not existing:
        # gh lists authenticated drafts as well as published releases.
        draft = subprocess.run(["gh","release","view",tag,"--repo",REPO,"--json","isDraft"],
                               capture_output=True, text=True)
        if draft.returncode or not json.loads(draft.stdout)["isDraft"]:
            gh("create", tag, "--draft", "--latest=false", "--target", os.environ["GITHUB_SHA"],
               "--title", "City database · " + manifest["generated_utc"][:10],
               "--notes", "Compact IP62 city database. Use an IP62-capable rs-geoip reader. Download the .bin.zst, verify SHA256SUMS, then install the .bin. See DATA-NOTICE.txt for attribution.")
    if not existing or existing["draft"]:
        if (out / ARCHIVE).stat().st_size >= CAP:
            raise ValueError("download exceeds the publication cap")
        gh("upload", tag, *(str(out / name) for name in [ARCHIVE, MANIFEST, "SHA256SUMS", NOTICE.name,
                                                           "zone-decisions.json", "zone-changes.tsv.gz"]), "--clobber")
        gh("edit", tag, "--draft=false", "--latest=false")
    # Recover safely if publishing succeeded but the state write failed. The
    # published artifact is authoritative even if a later GeoNames dump differs.
    published = github("/releases/tags/" + tag)
    remote = {a["name"]: a for a in published["assets"] if a["state"] == "uploaded"}
    if published["draft"] or not {ARCHIVE, MANIFEST, "SHA256SUMS", NOTICE.name,
                                     "zone-decisions.json", "zone-changes.tsv.gz"} <= remote.keys():
        raise ValueError("incomplete published release")
    with tempfile.TemporaryDirectory() as tmp:
        gh("download", tag, "--pattern", MANIFEST, "--dir", tmp)
        m = json.loads((Path(tmp) / MANIFEST).read_text())
    if (m["inputs"] != manifest["inputs"] or remote[ARCHIVE]["size"] >= CAP or
        remote[ARCHIVE]["size"] != m["artifacts"][ARCHIVE]["bytes"] or
        remote[ARCHIVE]["digest"] != "sha256:" + m["artifacts"][ARCHIVE]["sha256"]):
        raise ValueError("published archive failed metadata verification")
    return m["artifacts"][BIN]["sha256"]


def publish(work, pair):
    previous, sha = receipt()
    if previous.get("inputs") == pair or current_inputs() != pair:
        print("Already processed or superseded before publication")
        return
    m = prepare_assets(work, pair)
    status = decision(m, previous)
    tag = "city-ip62-" + pair["ipv4"] + "-" + pair["ipv6"]
    record = {**previous, "inputs": pair, "status": status, "candidate_bytes": m["artifacts"][ARCHIVE]["bytes"]}
    existing = github("/releases/tags/" + tag, missing_ok=True)
    if status == "published" or (existing and not existing["draft"]):
        record.update(bin_sha256=release(tag, work / "out", m), tag=tag, status="published")
    store_receipt(record, sha)
    print(json.dumps(record))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("mode", choices=["plan","fetch","publish"])
    parser.add_argument("work", type=Path)
    args = parser.parse_args()
    pair = checked_inputs()
    if args.mode == "plan":
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as out:
            print("run=" + str(needs_build(pair)).lower(), file=out)
    elif args.mode == "fetch":
        fetch(args.work, pair)
    else:
        publish(args.work, pair)
