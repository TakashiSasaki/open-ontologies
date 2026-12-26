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

    def test_retention_preserves_active_unknown_and_symlinks(self):
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            today = archiver.now().date()
            for age in (0, 1, 2, 180):
                folder = root / "archive" / (today - archiver.dt.timedelta(days=age)).isoformat()
                folder.mkdir(parents=True)
                (folder / "journal.jsonl").write_bytes(b"abc")
            (folder / "operator-notes").touch()
            (folder / "backend.jsonl").symlink_to(folder / "operator-notes")
            with patch.object(archiver, "MAX_ARCHIVE", 6):
                result = archiver.maintain(root, today, allow_compression=False)
            self.assertEqual(result["removed"], 2)
            self.assertEqual(result["bytes"], 6)
            self.assertTrue((folder / "operator-notes").exists())
            self.assertTrue((folder / "backend.jsonl").is_symlink())
            self.assertTrue((root / "archive" / today.isoformat() / "journal.jsonl").exists())

    def test_gzip_round_trip_and_conflict(self):
        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "journal.jsonl"
            path.write_bytes(b"sample")
            archiver.compress(path)
            self.assertFalse(path.exists())
            with archiver.gzip.open(str(path) + ".gz") as archived:
                self.assertEqual(archived.read(), b"sample")
            path.write_bytes(b"different")
            with self.assertRaises(ValueError):
                archiver.compress(path)
            self.assertEqual(path.read_bytes(), b"different")

    def test_pressure_does_not_advance_or_collect(self):
        with tempfile.TemporaryDirectory() as folder, (
            patch.object(archiver, "ROOT", Path(folder))
        ), patch.object(archiver, "pressure", return_value=True), patch.object(
            archiver, "collect_journal"
        ) as collect, patch.object(archiver.os, "umask"):
            with self.assertRaises(SystemExit):
                archiver.main()
            collect.assert_not_called()
            self.assertFalse((Path(folder) / "state.json").exists())
            self.assertTrue(json.loads((Path(folder) / "status.json").read_text())["low_space"])

    def test_batch_cursor_and_failed_append(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(archiver, "ROOT", Path(folder)):
            state = {}
            with patch.object(archiver, "BATCH", 1), patch.object(
                archiver, "command_records", return_value=[{"__CURSOR": "one"}, {"__CURSOR": "two"}]
            ):
                self.assertEqual(archiver.collect_journal(state), 1)
            self.assertEqual(state["journal_cursor"], "one")
            dest = next(Path(folder).rglob("journal.jsonl"))
            original = dest.read_bytes()
            with patch.object(archiver, "DAILY_FILE_LIMIT", len(original) + 4):
                with self.assertRaises(OSError):
                    archiver.append_records(Path(folder), "journal", [{}, {}])
            self.assertEqual(dest.read_bytes(), original)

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
