"""Stream both CSVs into the Rust builder and run the zone-aware IP62 checks."""
from pathlib import Path
import os
import subprocess
import sys

from fill_zones import fill_zones
from refresh import verify_feed_counts
from review_places import screen

def build(work, binaries):
    root = Path(__file__).resolve().parents[2]
    helper = binaries / "rs-geoip-city-refresh"
    feeds = [work / ("dbip-city-" + family + ".csv.gz") for family in ["ipv4", "ipv6"]]
    stats = work / "feed-stats.jsonl"
    with stats.open("wb") as log, subprocess.Popen(
        [sys.executable, root / "scripts/dbip-city-json.py", "--geonames", work / "cities500.zip", *feeds],
        stdout=subprocess.PIPE, stderr=log,
    ) as convert:
        try:
            subprocess.run([binaries / "build_ip_city_pack", "--input-json", "-", "--output-lz4", work / "source.lz4"],
                           stdin=convert.stdout, check=True)
        finally:
            convert.stdout.close()
        if convert.wait() != 0:
            raise RuntimeError("CSV conversion failed; see feed-stats.jsonl")
    verify_feed_counts(stats)
    subprocess.run([helper, "export", work], check=True)
    fill_zones(work)
    subprocess.run([helper, "pack", work], check=True)
    if os.environ.get("CITY_EVIDENCE_BIN") or os.environ.get("BOUNDARY_PACK"):
        out = work / "out"
        subprocess.run(
            ["bash", root / "scripts/audit-city.sh", out / "ip-city-packed-paged.bin"],
            env={**os.environ, "ZONE_CHANGES": str(out / "zone-changes.tsv.gz")},
            check=True,
        )
        screen(out / "ip-city-packed-paged.bin.review.jsonl", work / "cities500.zip")

if __name__ == "__main__":
    build(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve())
