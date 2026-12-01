"""Fill only empty city-zone slots, using the full 2026f polygons.

Usage: python fill_zones.py WORK_DIR
Inputs in WORK_DIR: cities.jsonl, timezones-with-oceans.geojson.zip, zone.tab
Outputs in WORK_DIR/out. An unresolved or ambiguous point stops the build.
"""
from collections import Counter, defaultdict
from pathlib import Path
import gzip
import hashlib
import json
import sys
import zipfile

import ijson
import numpy as np
import shapely
from shapely.geometry import shape

from refresh import BOUNDARY_HASH, ZONETAB_HASH


def checked(path, checksum):
    with path.open("rb") as source:
        if hashlib.file_digest(source, "sha256").hexdigest() != checksum:
            raise ValueError(f"checksum mismatch for {path.name}")
    return path


def fill_zones(work):
    out = work / "out"
    out.mkdir(exist_ok=True)
    archive = checked(work / "timezones-with-oceans.geojson.zip", BOUNDARY_HASH)
    country_file = checked(work / "zone.tab", ZONETAB_HASH)
    countries = defaultdict(set)
    for line in country_file.read_text("utf-8").splitlines():
        if line and not line.startswith("#"):
            country, _, zone, *_ = line.split("\t")
            countries[zone].update(country.split(","))

    missing = []
    point_index = {}
    known_china = defaultdict(set)
    with (work / "cities.jsonl").open(encoding="utf-8") as rows:
        for line in rows:
            city_id, lat, lon, cc, city, old = json.loads(line)
            if old is None:
                i = point_index.setdefault((lon, lat), len(point_index))
                missing.append((city_id, i, cc, city))
            elif cc == "CN":
                known_china[(lon, lat)].add(old)
    points = np.asarray(list(point_index), dtype=np.float64).reshape(-1, 2)
    x, y = points.T
    hits = [[] for _ in range(len(points))]
    with zipfile.ZipFile(archive) as source, source.open("combined-with-oceans.json") as data:
        for feature in ijson.items(data, "features.item", use_float=True):
            zone = feature["properties"]["tzid"]
            geometry = shape(feature["geometry"])
            shapely.prepare(geometry)
            west, south, east, north = geometry.bounds
            ids = np.flatnonzero((x >= west) & (x <= east) & (y >= south) & (y <= north))
            ids = ids[shapely.intersects_xy(geometry, x[ids], y[ids])]
            interior = shapely.contains_xy(geometry, x[ids], y[ids])
            for i, inside in zip(ids, interior):
                hits[i].append((zone, bool(inside)))

    counts = Counter()
    zones_by_city = {}
    exceptions = []
    reviewed = []
    for city_id, i, cc, city in missing:
        matches = hits[i]
        names = {z for z, _ in matches}
        if len(names) == 1:
            name = next(iter(names))
            how = "polygon_interior" if any(inside for _, inside in matches) else "polygon_edge"
        else:
            inside = {z for z, interior in matches if interior}
            candidates = inside or names
            same_country = {z for z in candidates if cc in countries[z]}
            if len(candidates) == 1:
                name = next(iter(candidates))
                how = "interior_over_edge"
            elif len(same_country) == 1:
                name = next(iter(same_country))
                how = "overlap_country"
            elif cc == "CN" and candidates == {"Asia/Shanghai", "Asia/Urumqi"}:
                known = known_china[tuple(points[i])] & candidates
                if len(known) == 1:
                    name = next(iter(known))
                    how = "dual_clock_existing_at_coordinates"
                else:
                    # The IANA asia source documents both Beijing and Xinjiang time.
                    # This is a display default, never evidence of the user's convention.
                    name = "Asia/Shanghai"
                    how = "dual_clock_beijing_default"
            else:
                exceptions.append(dict(id=city_id, point=points[i].tolist(), country=cc, city=city, candidates=sorted(candidates)))
                continue
            reviewed.append(dict(id=city_id, point=points[i].tolist(), country=cc, city=city, candidates=sorted(names), selected=name, reason=how))
        zones_by_city[city_id] = name
        counts[how] += 1
        if name.startswith("Etc/GMT"):
            counts["ocean_zone_ids"] += 1

    report = dict(distinct_missing_coordinates=len(points), missing_city_records=len(missing), counts=dict(counts), exceptions=len(exceptions), overlaps=reviewed)
    (work/"boundary-report.json").write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")
    (work/"exceptions.json").write_text(json.dumps(exceptions, indent=2, ensure_ascii=False), encoding="utf-8")
    print({**report, "overlaps":len(reviewed)}, flush=True)
    if exceptions:
        raise ValueError("Ambiguous or uncovered coordinates require review; see exceptions.json")
    with (out/"zone-changes.tsv.gz").open("wb") as raw, gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as dest:
        for city_id, name in sorted(zones_by_city.items()):
            dest.write(f"{city_id}\t{name}\n".encode("ascii"))


if __name__ == "__main__":
    fill_zones(Path(sys.argv[1]))
