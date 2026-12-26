#!/usr/bin/python3
"""Regression tests for native Open Ontologies log archiving."""
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

ARCHIVER_PATH = Path(__file__).resolve().parents[1] / "deploy/rootfs/archive-logs.py"
spec = importlib.util.spec_from_file_location("archive_logs_rootfs", ARCHIVER_PATH)
archiver = importlib.util.module_from_spec(spec)
spec.loader.exec_module(archiver)


class NativeLogArchiverTests(unittest.TestCase):
    def test_retired_source_dropped_without_resetting_cursors(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            state = root / "state.json"
            state.write_text(json.dumps({"obsolete": {}, "last_success": {"backend": "old"},
                                         "journal_cursor": "cursor", "access_offsets": {"file": 33}}))
            with (
                patch.object(archiver, "ROOT", root),
                patch.object(archiver, "collect_journal", return_value=0),
                patch.object(archiver, "collect_access", return_value=0),
                patch.object(archiver.shutil, "disk_usage") as disk,
                patch.object(archiver.os, "umask"),
            ):
                disk.return_value.total = disk.return_value.free = 20 * 1024**3
                archiver.main()
            result = json.loads(state.read_text())
            self.assertEqual(set(result), {"journal_cursor", "access_offsets", "last_success"})
            self.assertEqual(result["journal_cursor"], "cursor")
            self.assertEqual(result["access_offsets"], {"file": 33})
            self.assertEqual(set(result["last_success"]), {"journal", "caddy-access"})

    def test_native_service_unit_is_in_incremental_journal_filter(self):
        captured = {}
        state = {}

        def records(command, convert):
            captured["command"] = command
            yield {
                "__CURSOR": "s=cursor-native-test",
                "_SYSTEMD_UNIT": "open-ontologies.service",
                "MESSAGE": "native server test record",
            }

        with tempfile.TemporaryDirectory() as temp_dir:
            with patch.object(archiver, "ROOT", Path(temp_dir)), \
                 patch.object(archiver, "command_records", side_effect=records):
                self.assertEqual(archiver.collect_journal(state), 1)

        self.assertIn("_SYSTEMD_UNIT=open-ontologies.service", captured["command"])
        self.assertEqual(state["journal_cursor"], "s=cursor-native-test")


if __name__ == "__main__":
    unittest.main(verbosity=2)
