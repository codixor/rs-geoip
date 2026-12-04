import json
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from zipfile import ZipFile

from review_places import screen


class Places(unittest.TestCase):
    def test_homonyms_country_dateline_missing_and_incomplete(self):
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "review.jsonl"
            source = Path(tmp) / "cities500.zip"
            with ZipFile(source, "w") as archive:
                archive.writestr(
                    "cities500.txt",
                    "".join(
                        f"{i}\tTown\tTown\t\t0\t{x}\tP\tPPL\t{cc}\t\tA\n"
                        for i, x, cc in [
                            (1, 5, "FJ"),
                            (2, -179.99, "FJ"),
                            (3, 179.99, "US"),
                        ]
                    ),
                )
            rows = [
                {"id": i, "country": "FJ", "city": name, "latitude": 0, "longitude": x}
                for i, (name, x) in enumerate(
                    [("town", 179.99), ("Town", 20), ("Missing", 0)]
                )
            ]
            path.write_text(
                "\n".join(
                    map(json.dumps, [{}, *rows, {"complete": True, "flagged": 3}])
                )
            )
            screen(path, source)
            _, near, far, unknown, end = map(
                json.loads, path.with_suffix(".places.jsonl").read_text().splitlines()
            )
            self.assertEqual(near["same_name_candidates"], 2)
            self.assertEqual(near["geonames_id"], "2")
            self.assertFalse(near["distant_name"])
            self.assertTrue(far["distant_name"])
            self.assertNotIn("nearest_km", unknown)
            self.assertTrue(end["complete"])
            path.write_text('{}\n{"complete": false}')
            with self.assertRaises(ValueError):
                screen(path, source)
