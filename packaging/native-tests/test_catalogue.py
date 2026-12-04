import importlib.util
import json
import sys
import tempfile
import unittest
from pathlib import Path


MODULE_SPEC = importlib.util.spec_from_file_location("native_catalogue", Path(__file__).with_name("catalogue.py"))
sys.dont_write_bytecode = True
catalogue = importlib.util.module_from_spec(MODULE_SPEC)
MODULE_SPEC.loader.exec_module(catalogue)


class CatalogueCompilerTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.specs = self.root / "specs"
        self.dist = self.root / "dist"
        self.specs.mkdir()
        self.dist.mkdir()
        (self.dist / "family-bin").write_bytes(b"first executable bytes")

    def tearDown(self):
        self.tmp.cleanup()

    def add_spec(self, filename, operation="demo/run", package="family-bin"):
        spec = {
            "module_id": "thot.demo",
            "package": package,
            "target": "x86_64-unknown-linux-musl",
            "capabilities": ["process.argv"],
            "operations": [operation],
            "parameter_specs": {operation: {"value": {"kind": "text", "required": True}}},
        }
        (self.specs / filename).write_text(json.dumps(spec))

    def test_catalogue_pins_target_capabilities_and_parameters_without_delivery_injection(self):
        self.add_spec("family.json")
        catalogue.compile_catalogue(self.specs, self.dist, "1.2.3")
        entry = json.loads((self.dist / "catalogue.json").read_text())["demo/run"]
        self.assertEqual(entry["target"], "x86_64-unknown-linux-musl")
        self.assertEqual(entry["capabilities"][1]["id"], "module.native-args")
        self.assertEqual(entry["capabilities"][1]["version"], 2)
        self.assertEqual(entry["parameter_specs"]["value"]["kind"], "text")
        self.assertNotIn("delivery_parameter", entry)

    def test_rejects_duplicate_operations(self):
        self.add_spec("one.json")
        self.add_spec("two.json", package="family-bin")
        with self.assertRaisesRegex(ValueError, "duplicate catalogue operation"):
            catalogue.compile_catalogue(self.specs, self.dist, "1.2.3")

    def test_rejects_obsolete_or_unknown_parameter_spec_fields(self):
        self.add_spec("family.json")
        spec = json.loads((self.specs / "family.json").read_text())
        spec["parameter_specs"]["demo/run"]["value"]["delivery_parameter"] = True
        (self.specs / "family.json").write_text(json.dumps(spec))
        with self.assertRaisesRegex(ValueError, "unknown keys"):
            catalogue.compile_catalogue(self.specs, self.dist, "1.2.3")

    def test_stats_parameter_specs_match_the_handler(self):
        spec = json.loads(Path(__file__).with_name("stats.json").read_text())
        for operation in spec["operations"]:
            parameters = spec["parameter_specs"][operation]
            prior_parameter = spec["prior_results_parameter"].get(operation)
            if prior_parameter:
                self.assertIn(prior_parameter, parameters)
                self.assertEqual(parameters[prior_parameter]["cardinality"], "many")
        self.assertIn("aggr/select", spec["operations"])
        self.assertIn("aggr/join", spec["operations"])
        self.assertIn("import/csv", spec["operations"])
        self.assertNotIn("tests", spec["parameter_specs"]["import/csv"])


if __name__ == "__main__":
    unittest.main()
