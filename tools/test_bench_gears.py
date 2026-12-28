"""sunrise-ctl prints UTF-8 JSON, regardless of the operating system locale."""
import sys
import unittest

from bench_gears import Ctl


class ControllerTest(unittest.TestCase):
    def test_localized_command_reply(self):
        ctl = Ctl(sys.executable)
        payload = '{"chat":["Изменён блок"]}'.encode("utf-8")
        reply = ctl("-c", f"import sys; sys.stdout.buffer.write({payload!r})")
        self.assertEqual(reply["chat"], ["Изменён блок"])


if __name__ == "__main__":
    unittest.main()
