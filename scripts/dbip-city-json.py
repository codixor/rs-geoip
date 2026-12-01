"""Stream sapics DB-IP city CSV.gz files as JSON lines for build_ip_city_pack.

Keep the feed's coordinates. Fill a missing zone only when nearby GeoNames
cities500 entries matching the country and name agree on one zone.
"""
import argparse
import csv
import functools
import gzip
import io
import json
import math
import sys
import unicodedata
import zipfile
from collections import defaultdict


def city_key(name):
    return " ".join(unicodedata.normalize("NFC", name).casefold().split())


def zone_resolver(archive):
    places = defaultdict(list)
    with zipfile.ZipFile(archive) as source, source.open("cities500.txt") as data:
        for line in io.TextIOWrapper(data, encoding="utf-8"):
            row = line.rstrip("\r\n").split("\t")
            if row[17]:
                for key in {city_key(row[1]), city_key(row[2])} - {""}:
                    places[(row[8], key)].append(
                        (math.radians(float(row[4])), math.radians(float(row[5])), row[17])
                    )
    # Haversine distance on a sphere; 10 km maximum separation.
    limit = math.sin(10 / (2 * 6371.0088)) ** 2

    @functools.lru_cache(maxsize=131072)
    def resolve(country, city, lat, lon):
        near = set()
        phi, lam = map(math.radians, (lat, lon))
        for plat, plon, zone in places.get((country, city_key(city)), ()):
            dist = math.sin((plat - phi) / 2) ** 2
            dist += math.cos(phi) * math.cos(plat) * math.sin((plon - lam) / 2) ** 2
            if dist <= limit:
                near.add(zone)
        return next(iter(near)) if len(near) == 1 else None

    return resolve


def convert(source, resolve, output, samples):
    count = emitted = zoned = 0
    with gzip.open(source, "rt", encoding="utf-8-sig", newline="") as data:
        for row in csv.reader(data):
            count += 1
            start, end, country, _, _, city, _, lat, lon, zone = row
            if not lat.strip() or not lon.strip():
                continue
            lat, lon = float(lat), float(lon)
            if not (-90 <= lat <= 90 and -180 <= lon <= 180):
                raise ValueError(f"out-of-bounds coordinates at {source} row {count}")
            zone = zone.strip() or resolve(country, city, lat, lon)
            record = dict(ip_range_start=start, ip_range_end=end, city_name=city,
                          country_code=country, latitude=lat, longitude=lon, timezone=zone)
            line = json.dumps(record, ensure_ascii=False, separators=(",", ":")) + "\n"
            output.write(line)
            if samples is not None and emitted % 4096 == 0:
                samples.write(line)
            emitted += 1
            zoned += zone is not None
    return dict(rows=count, emitted=emitted, with_zone=zoned,
                without_zone=emitted-zoned, missing_coordinates=count-emitted)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--geonames", required=True, help="GeoNames cities500.zip")
    parser.add_argument("--samples", help="save every 4096th emitted row from each feed")
    parser.add_argument("feeds", nargs="+", help="sapics DB-IP city CSV.gz (text IPs)")
    args = parser.parse_args()
    resolve = zone_resolver(args.geonames)
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    samples = open(args.samples, "x", encoding="utf-8") if args.samples else None
    try:
        for feed in args.feeds:
            stats = convert(feed, resolve, sys.stdout, samples)
            print(json.dumps(dict(feed=feed, **stats)), file=sys.stderr, flush=True)
    finally:
        if samples is not None:
            samples.close()


if __name__ == "__main__":
    main()
