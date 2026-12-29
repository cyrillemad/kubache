"""Tests for the offline Sunrise startup list."""
import io
import unittest
import zipfile
import zlib

from always_active_index import scan


def region(*records):
    data = bytearray(8192)
    for slot, payload in records:
        compressed = zlib.compress(payload)
        data[4 * slot:4 * slot + 4] = (len(data) // 4096).to_bytes(3, "big") + b"\x01"
        entry = (len(compressed) + 1).to_bytes(4, "big") + b"\x02" + compressed
        data.extend(entry.ljust(4096, b"\0"))
    return data


class StartupList(unittest.TestCase):
    def test_sunrise_backup(self):
        with zipfile.ZipFile(io.BytesIO(), "w") as archive:
            root = "world/dimensions/minecraft/"
            archive.writestr(root + "overworld/region/r.-1.-2.mca", region(
                (0, b"create:kinetic\0create:fields\0create:track"),
                (2, b"create:zinc_ore\0create:deepslate_zinc_ore"),
                (31, b"create:track\0create:belt\0create:shaft"),
                (32, b"create:track_station"),
                (45, b"create:track_signal"),
            ))
            archive.writestr(root + "the_nether/region/r.0.0.mca",
                             region((33, b"createdieselgenerators:diesel_engine")))
            archive.writestr(root + "overworld/entities/r.0.0.mca", region((0, b"create:belt")))
            self.assertEqual(scan(archive), (6, [
                ("minecraft:overworld", -32, -63),
                ("minecraft:overworld", -19, -63),
                ("minecraft:overworld", -1, -64),
                ("minecraft:the_nether", 1, 1),
            ]))

    def test_corrupt_region_rejected(self):
        with zipfile.ZipFile(io.BytesIO(), "w") as archive:
            archive.writestr("dimensions/minecraft/overworld/region/r.0.0.mca", b"bad")
            with self.assertRaises(ValueError):
                scan(archive)


if __name__ == "__main__":
    unittest.main()
