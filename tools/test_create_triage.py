import io
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import patch

import create_triage as triage


class JournalTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.enterContext(
            patch.object(triage, "LOG", Path(tmp.name) / "logs" / "events.jsonl")
        )
        self.output = self.enterContext(redirect_stdout(io.StringIO()))
        docs = Path(tmp.name) / "docs"
        self.enterContext(patch.object(triage, "DOCS", docs))
        docs.mkdir()
        (docs / "BACKLOG.md").write_text("## SEAT-01 Seat\n## WHEEL-01 Wheel\n", encoding="utf-8")
        (docs / "OBSERVATIONS.md").write_text(
            "| seat1 | SEAT-01 | Seat |\n| w1 | WHEEL-01 | Left |\n| w2 | WHEEL-01 | Right |\n",
            encoding="utf-8",
        )
        self.initial = triage.notes()

    def test_public_checkout_without_private_notes(self):
        with patch.object(triage, "DOCS", triage.DOCS / "absent"):
            self.assertEqual(triage.cases(), {"INBOX"})
            self.assertEqual(triage.notes(), {})
            key = triage.add("New world")
            self.assertEqual(triage.notes(), {key: ("INBOX", "New world")})

    def test_play(self):
        with patch(
            "builtins.input",
            side_effect=["", "плашка", "плашка", "! дюп", "/list", "/q"],
        ):
            triage.play()
        self.assertIn("×2 плашка", self.output.getvalue())
        self.assertIn("! дюп", self.output.getvalue())
        self.assertEqual(len(triage.notes()), len(self.initial) + 3)

    def test_group_and_reassign(self):
        keys = [triage.add(text) for text in ("колесо", "сосед")]
        triage.link("WHEEL-01", keys)
        triage.link("INBOX", keys[:1])
        self.assertEqual(triage.notes()[keys[0]], ("INBOX", "колесо"))
        self.assertEqual(triage.notes()[keys[1]], ("WHEEL-01", "сосед"))
        self.assertEqual(len(triage.LOG.read_text(encoding="utf-8").splitlines()), 4)

    def test_invalid_batch(self):
        for case, ids in [("FAKE-99", ["w1"]), ("WHEEL-01", ["s1", "unknown"])]:
            with self.assertRaises(ValueError):
                triage.link(case, ids)
        self.assertFalse(triage.LOG.exists())
        self.assertEqual(self.initial["seat1"][0], "SEAT-01")

    def test_seed_only(self):
        triage.report()
        self.assertFalse(triage.LOG.exists())
        self.assertEqual(self.initial["w1"][0], self.initial["w2"][0])


if __name__ == "__main__":
    unittest.main()
