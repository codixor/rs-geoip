"""Screen flagged records against GeoNames. Never move an IP or choose a clock."""

import hashlib
import json
import math
import unicodedata
from pathlib import Path
from zipfile import ZipFile


def normalized(name):
    return " ".join(unicodedata.normalize("NFC", name).casefold().split())


def distance_km(a, b):
    y, x, lat, lon = map(math.radians, (*a, *b))
    h = (
        math.sin((lat - y) / 2) ** 2
        + math.cos(y) * math.cos(lat) * math.sin((lon - x) / 2) ** 2
    )
    return 12742 * math.asin(math.sqrt(min(1, max(0, h))))


def screen(report, source):
    """Write a separate, snapshot-bound report for human review of homonyms."""
    report = Path(report)
    with report.open(encoding="utf8") as stream:
        header = json.loads(next(stream))
        rows = [json.loads(line) for line in stream]
    end = rows.pop()
    if not end.get("complete") or end["flagged"] != len(rows):
        raise ValueError("incomplete geography review")
    wanted = {(r["country"], normalized(r["city"])): [] for r in rows}
    with ZipFile(source) as archive, archive.open("cities500.txt") as data:
        for line in data:
            fields = line.decode().rstrip("\n").split("\t")
            for name in {normalized(s) for s in fields[1:3] if s}:
                matches = wanted.get((fields[8], name))
                if matches is not None:
                    matches.append(
                        (fields[0], fields[10], float(fields[4]), float(fields[5]))
                    )
    with Path(source).open("rb") as stream:
        header["geonames_sha256"] = hashlib.file_digest(stream, "sha256").hexdigest()
    with report.with_suffix(".places.jsonl").open("w", encoding="utf8") as out:
        print(json.dumps(header), file=out)
        for row in rows:
            point = row["latitude"], row["longitude"]
            matches = wanted[row["country"], normalized(row["city"])]
            best = min(
                (
                    (distance_km(point, (y, x)), gid, admin)
                    for gid, admin, y, x in matches
                ),
                default=None,
            )
            result = {"id": row["id"], "same_name_candidates": len(matches)}
            if best:
                km, gid, admin = best
                result.update(
                    nearest_km=round(km, 3),
                    geonames_id=gid,
                    admin1=admin,
                    distant_name=km > 10,
                )
            print(json.dumps(result), file=out)
        print(json.dumps({"complete": True, "screened": len(rows)}), file=out)
