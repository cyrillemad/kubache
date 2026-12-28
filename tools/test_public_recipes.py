"""Regression checks for the base and extended public profiles."""
import json
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CREATE = ROOT / "mods/create-sunrise/create/data/create/recipe"
OVERLAY = ROOT / "game/create-builtin/data"
REVISION = ROOT / "revisions.json"
CUSTOM = REVISION.exists() and "server" in json.loads(REVISION.read_text(encoding="utf-8"))


@unittest.skipIf(CUSTOM, "server overlays have their own balance tests")
class PublicRecipes(unittest.TestCase):
    def recipe(self, kind, block):
        path = Path(kind) / (block + ".json")
        self.assertFalse((OVERLAY / "create/recipe" / path).exists(), str(path))
        data = json.loads((CREATE / path).read_text(encoding="utf-8"))
        self.assertEqual(data["type"], "create:" + kind)
        self.assertEqual(data["ingredients"], ["minecraft:" + block])
        return [(r["id"], r.get("count", 1), r.get("chance", 1)) for r in data["results"]]

    def test_renewable_iron(self):
        self.assertEqual(self.recipe("milling", "cobblestone"), [("minecraft:gravel", 1, 1)])
        self.assertIn(("minecraft:iron_nugget", 1, 0.125), self.recipe("splashing", "gravel"))

    def test_gold_and_tuff(self):
        self.assertIn(("minecraft:gold_nugget", 3, 0.125), self.recipe("splashing", "red_sand"))
        self.assertIn(("minecraft:gold_nugget", 1, 0.02), self.recipe("splashing", "soul_sand"))
        tuff = self.recipe("crushing", "tuff")
        for metal in ("minecraft:iron", "minecraft:gold", "create:copper", "create:zinc"):
            self.assertIn((metal + "_nugget", 1, 0.1), tuff)

    def test_world_generation(self):
        modifiers = OVERLAY / "createoreexcavation/neoforge/biome_modifier"
        for name in ("no_ancient_debris", "vein_only_diamonds", "vein_only_diamonds_fossils"):
            self.assertFalse((modifiers / (name + ".json")).exists(), name)


if __name__ == "__main__":
    unittest.main()
