import os
from pathlib import Path
import tempfile
from unittest import TestCase
from unittest.mock import patch

import qa_incidents as qa


class IncidentTests(TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.game = self.home / "game"
        self.folder = self.game / "mineagent" / "incidents" / "case"
        self.folder.mkdir(parents=True)
        self.out = self.home / "archive" / "incidents"
        env = patch.dict(os.environ, MINEAGENT_QA_INCIDENTS=str(self.out))
        env.start()
        self.addCleanup(env.stop)

    def test_disabled_or_missing(self):
        del os.environ["MINEAGENT_QA_INCIDENTS"]
        self.assertIsNone(qa.retain(self.game))
        os.environ["MINEAGENT_QA_INCIDENTS"] = str(self.out)
        self.folder.rmdir()
        self.assertIsNone(qa.retain(self.game))
        self.folder.parent.rmdir()
        self.assertIsNone(qa.retain(self.game))
        self.assertFalse(self.out.exists())

    def test_private_unique_archive_after_cleanup(self):
        with tempfile.TemporaryDirectory(dir=self.home) as game:
            folder = Path(game) / "mineagent" / "incidents" / "case"
            folder.mkdir(parents=True)
            for name in qa.FILES | {"other"}:
                (folder / name).write_bytes(name.encode() + b"\x00")
            one = qa.retain(Path(game))
            (folder / "incident.json").write_bytes(b"next")
            two = qa.retain(Path(game))
            self.assertTrue((folder / "incident.json").exists())
        self.assertFalse(folder.exists())
        self.assertNotEqual(one, two)
        self.assertEqual((two / "case/incident.json").read_bytes(), b"next")
        self.assertEqual({p.name for p in (one / "case").iterdir()}, qa.FILES)
        for name in qa.FILES:
            self.assertEqual((one / "case" / name).read_bytes(), name.encode() + b"\x00")
        for p in [self.out, one, *one.rglob("*")]:
            self.assertEqual(p.stat().st_mode & 0o077, 0)

    def test_private_root_outside_game_only(self):
        self.out.mkdir(parents=True)
        self.out.chmod(0o755)
        for dest in ("relative", self.out, self.game / "nested", self.home / ".." / "archive"):
            os.environ["MINEAGENT_QA_INCIDENTS"] = str(dest)
            with self.assertRaises(ValueError):
                qa.retain(self.game)

    def test_no_symlinked_paths(self):
        outside = self.home / "outside"
        outside.mkdir()
        self.out.parent.symlink_to(outside)
        with self.assertRaises(OSError):
            qa.retain(self.game)
        self.assertEqual(list(outside.iterdir()), [])
        self.out.parent.unlink()
        self.folder.rmdir()
        self.folder.symlink_to(outside)
        with self.assertRaises(OSError):
            qa.retain(self.game)
        link = self.home / "redirect"
        link.symlink_to(self.game)
        with self.assertRaises(OSError):
            qa.retain(link)

    def test_no_symlinks_hardlinks_or_pipes(self):
        src = self.home / "private"
        src.write_text("do not copy")
        p = self.folder / "incident.json"
        for create in (lambda: p.symlink_to(src), lambda: p.hardlink_to(src), lambda: os.mkfifo(p)):
            create()
            with self.assertRaises(ValueError):
                qa.retain(self.game)
            p.unlink()
        self.assertFalse(list(self.out.rglob("incident.json")))
        self.assertEqual(src.read_text(), "do not copy")
