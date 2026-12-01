from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import refresh

PAIR = {"ipv4": "a" * 64, "ipv6": "b" * 64}
PRIOR = {"inputs": {**PAIR, "ipv4": "0" * 64}, "tag": "old", "bin_sha256": "c" * 64, "status": "published"}


def candidate(size, digest="d" * 64):
    return {"inputs": PAIR, "artifacts": {refresh.BIN: {"sha256": digest}, refresh.ARCHIVE: {"bytes": size}}}


class PublicationTests(unittest.TestCase):
    def test_exclusive_cap(self):
        for size, status in [(refresh.CAP-1, "published"), (refresh.CAP, "oversize"), (refresh.CAP+1, "oversize")]:
            self.assertEqual(refresh.decision(candidate(size), PRIOR), status)

    def test_unchanged_or_superseded_inputs_skip_work(self):
        with patch.object(refresh, "receipt", return_value=({"inputs": PAIR}, "sha")), patch.object(refresh, "current_inputs") as get:
            self.assertFalse(refresh.needs_build(PAIR))
            get.assert_not_called()
        with patch.object(refresh, "receipt", return_value=(PRIOR, "sha")), patch.object(refresh, "current_inputs", return_value=PRIOR["inputs"]):
            self.assertFalse(refresh.needs_build(PAIR))

    def test_gate_keeps_last_accepted_release(self):
        for pack, status in [(candidate(refresh.CAP), "oversize"), (candidate(10, PRIOR["bin_sha256"]), "identical")]:
            with patch.object(refresh, "receipt", return_value=(PRIOR, "sha")), patch.object(refresh, "current_inputs", return_value=PAIR), \
                patch.object(refresh, "prepare_assets", return_value=pack), patch.object(refresh, "github", return_value=None), \
                patch.object(refresh, "store_receipt") as save, patch.object(refresh, "release") as publish:
                refresh.publish(Path("."), PAIR)
                publish.assert_not_called()
                record, sha = save.call_args.args
                self.assertEqual((record["tag"],record["bin_sha256"],record["status"],record["inputs"],sha),
                                 ("old",PRIOR["bin_sha256"],status,PAIR,"sha"))

    def test_receipt_written_only_after_verified_success(self):
        with patch.object(refresh, "receipt", return_value=(PRIOR, "sha")), patch.object(refresh, "current_inputs", return_value=PAIR), \
            patch.object(refresh, "prepare_assets", return_value=candidate(10)), patch.object(refresh, "github", return_value=None), \
            patch.object(refresh, "store_receipt") as save, patch.object(refresh, "release", side_effect=OSError("upload failed")) as publish:
            with self.assertRaises(OSError):
                refresh.publish(Path("."), PAIR)
            save.assert_not_called()
            publish.side_effect = None
            publish.return_value = "d" * 64
            refresh.publish(Path("."), PAIR)
            record, sha = save.call_args.args
            self.assertEqual(sha, "sha")
            self.assertEqual(record["inputs"], PAIR)
            self.assertEqual(record["status"], "published")
            self.assertEqual(record["bin_sha256"], publish.return_value)
            self.assertTrue(record["tag"].startswith("city-ip62-"))

    def test_feed_coverage_is_required(self):
        with tempfile.TemporaryDirectory() as d:
            log = Path(d) / "stats"
            for text in ["", '{"rows":2,"emitted":1,"missing_coordinates":1}\n'*2]:
                log.write_text(text)
                with self.assertRaises(ValueError):
                    refresh.verify_feed_counts(log)
            log.write_text('{"rows":1,"emitted":1,"missing_coordinates":0}\n'*2)
            refresh.verify_feed_counts(log)


if __name__ == "__main__":
    unittest.main()
