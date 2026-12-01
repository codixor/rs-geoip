"""Small source-to-install check. Set CITY_REFRESH_BINARIES to opt in."""
import csv
import gzip
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

import refresh


@unittest.skipUnless(os.environ.get("CITY_REFRESH_BINARIES"), "requires built Rust tools")
class PipelineTest(unittest.TestCase):
    def test_build_enrich_package_and_install(self):
        from build import build
        binaries = Path(os.environ["CITY_REFRESH_BINARIES"]).resolve()
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            rows = [
                ("ipv4", "192.0.2.1", "192.0.2.9", "AE", "Dubai", "25.2", "55.3", ""),
                ("ipv6", "2001:db8::1", "2001:db8::9", "FR", "Paris", "48.9", "2.3", "Europe/Paris"),
            ]
            inputs = {}
            for family, start, end, cc, city, lat, lon, zone in rows:
                path = work / f"dbip-city-{family}.csv.gz"
                with gzip.open(path, "wt", newline="", encoding="utf-8") as out:
                    csv.writer(out).writerow([start, end, cc, "", "", city, "", lat, lon, zone])
                inputs[family] = refresh.digest(path)
            with ZipFile(work / "cities500.zip", "w") as archive:
                archive.writestr("cities500.txt", "")
            feature = {
                "type": "Feature", "properties": {"tzid": "Asia/Dubai"},
                "geometry": {"type": "Polygon", "coordinates": [[[54,24],[56,24],[56,26],[54,26],[54,24]]]},
            }
            boundary = work / "timezones-with-oceans.geojson.zip"
            with ZipFile(boundary, "w") as archive:
                archive.writestr("combined-with-oceans.json", json.dumps({"type":"FeatureCollection","features":[feature]}))
            table = work / "zone.tab"
            table.write_text("AE\t+2518+05518\tAsia/Dubai\n", encoding="ascii")
            sources = [{"file": p.name, "sha256": refresh.digest(p)} for p in sorted(work.iterdir())]
            (work / "sources.json").write_text(json.dumps(sources), encoding="utf-8")
            # Pin the synthetic inputs for this run. Production uses the release checksums.
            with patch("fill_zones.BOUNDARY_HASH", refresh.digest(boundary)), patch("fill_zones.ZONETAB_HASH", refresh.digest(table)):
                build(work, binaries)
            manifest = refresh.prepare_assets(work, inputs)
            self.assertEqual(manifest["verification"], {"cities":2,"ipv4_ranges":1,"ipv6_ranges":1,"time_zones":2})
            self.assertEqual(refresh.decision(manifest, {}), "published")
            app = work / "app"
            app.mkdir()
            shutil.copyfile(work / "out" / refresh.ARCHIVE, app / refresh.ARCHIVE)
            cli = binaries / "lookup_ip_city_pack_paged"
            subprocess.run([cli, "--install-zst", refresh.ARCHIVE], cwd=app, check=True)
            self.assertEqual([p.name for p in app.iterdir()], [refresh.BIN])
            self.assertEqual(refresh.digest(app / refresh.BIN), manifest["artifacts"][refresh.BIN]["sha256"])
            for address, expected in [("192.0.2.5", "Asia/Dubai"), ("2001:db8::5", "Europe/Paris")]:
                lookup = subprocess.check_output([cli, "--input-bin", refresh.BIN, "--ip", address], cwd=app)
                self.assertEqual(json.loads(lookup)["time_zone"], expected)
