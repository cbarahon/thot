#!/usr/bin/env python3
"""Build a release catalogue for the native binaries in the staging directory."""
import hashlib
import json
import sys
from pathlib import Path


def main():
    directory = Path(sys.argv[1])
    version = sys.argv[2].removeprefix("v")
    catalogue = {}
    for spec_path in sorted(Path(__file__).parent.glob("*.json")):
        spec = json.loads(spec_path.read_text())
        package = spec["package"]
        manifest_name = f"{package}.json"
        with (directory / package).open("rb") as binary:
            hasher = hashlib.sha256()
            for chunk in iter(lambda: binary.read(1024 * 1024), b""):
                hasher.update(chunk)
            digest = hasher.hexdigest()
        capabilities = [
            {"id": name, "version": 1}
            for name in [
                "module.linux-x86_64-elf",
                "module.native-args-context",
                *spec["capabilities"],
            ]
        ]
        if any(spec.get("output_specs", {}).values()):
            capabilities.append({"id": "module.native-args-context", "version": 2})
        manifest = {
            "manifest_version": 1,
            "module_id": spec["module_id"],
            "version": version,
            "package_sha256": digest,
            "capabilities": capabilities,
        }
        (directory / manifest_name).write_text(json.dumps(manifest, indent=2) + "\n")
        for operation, parameter in spec["operations"].items():
            if operation in catalogue:
                raise ValueError(f"duplicate catalogue operation: {operation}")
            catalogue[operation] = {
                "manifest": manifest_name,
                "package": package,
                "delivery_parameter": parameter,
                "prior_results_parameter": spec.get("prior_results_parameters", {}).get(operation),
                "parameter_specs": spec.get("parameter_specs", {}).get(operation, {}),
                "output_specs": spec.get("output_specs", {}).get(operation, []),
            }
    (directory / "catalogue.json").write_text(json.dumps(catalogue, indent=2) + "\n")


if __name__ == "__main__":
    main()
