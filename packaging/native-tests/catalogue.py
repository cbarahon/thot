#!/usr/bin/env python3
"""Build a release catalogue for the native binaries in the staging directory."""
import hashlib
import json
import sys
from pathlib import Path

KINDS = {"any", "text", "url", "account", "file", "directory", "query", "integer", "boolean"}


def validate_operation_name(operation):
    parts = operation.split("/")
    if len(parts) != 2 or not all(part and all(c.isascii() and (c.isalnum() or c in "_.-") for c in part) for part in parts):
        raise ValueError(f"invalid operation reference: {operation!r}")


def validate_parameter_specs(operation, specs):
    if not isinstance(specs, dict):
        raise ValueError(f"{operation}: parameter_specs must be an object")
    for name, spec in specs.items():
        if not name or not isinstance(spec, dict):
            raise ValueError(f"{operation}: invalid parameter declaration {name!r}")
        unknown = set(spec) - {"kind", "cardinality", "required", "default", "max_bytes"}
        if unknown:
            raise ValueError(f"{operation}.{name}: unknown keys: {', '.join(sorted(unknown))}")
        if spec.get("kind") not in KINDS:
            raise ValueError(f"{operation}.{name}: invalid or missing kind")
        if spec.get("cardinality", "one") not in {"one", "many"}:
            raise ValueError(f"{operation}.{name}: invalid cardinality")
        if "required" in spec and not isinstance(spec["required"], bool):
            raise ValueError(f"{operation}.{name}: required must be boolean")
        if "max_bytes" in spec and (not isinstance(spec["max_bytes"], int) or spec["max_bytes"] <= 0):
            raise ValueError(f"{operation}.{name}: max_bytes must be positive")


def main():
    compile_catalogue(Path(__file__).parent, Path(sys.argv[1]), sys.argv[2].removeprefix("v"))


def compile_catalogue(spec_directory, directory, version):
    catalogue = {}
    for spec_path in sorted(spec_directory.glob("*.json")):
        spec = json.loads(spec_path.read_text())
        required = {"module_id", "package", "target", "capabilities", "operations"}
        if not required.issubset(spec):
            raise ValueError(f"{spec_path}: missing {', '.join(sorted(required - set(spec)))}")
        target = spec.get("target")
        if not isinstance(target, str) or not target:
            raise ValueError(f"{spec_path}: missing target")
        package = spec["package"]
        if not isinstance(package, str) or Path(package).name != package:
            raise ValueError(f"{spec_path}: package must be a filename")
        if not isinstance(spec["module_id"], str) or not spec["module_id"]:
            raise ValueError(f"{spec_path}: module_id must be non-empty")
        manifest_name = f"{package}.json"
        with (directory / package).open("rb") as binary:
            hasher = hashlib.sha256()
            for chunk in iter(lambda: binary.read(1024 * 1024), b""):
                hasher.update(chunk)
            digest = hasher.hexdigest()
        manifest = {
            "manifest_version": 1,
            "module_id": spec["module_id"],
            "version": version,
            "package_sha256": digest,
            "capabilities": [
                {"id": "module.linux-x86_64-elf", "version": 1},
                {"id": "module.native-args", "version": 2},
                *[{"id": name, "version": 1} for name in spec["capabilities"]],
            ],
        }
        (directory / manifest_name).write_text(json.dumps(manifest, indent=2) + "\n")
        operations = spec.get("operations")
        if not isinstance(operations, list) or not operations or not all(isinstance(item, str) for item in operations):
            raise ValueError(f"{spec_path}: operations must be a non-empty list of operation names")
        parameter_catalogue = spec.get("parameter_specs", {})
        if not isinstance(parameter_catalogue, dict) or set(parameter_catalogue) - set(operations):
            raise ValueError(f"{spec_path}: parameter_specs contains an unknown operation")
        for operation in operations:
            validate_operation_name(operation)
            validate_parameter_specs(operation, parameter_catalogue.get(operation, {}))
        prior_parameters = spec.get("prior_results_parameter", {})
        if isinstance(prior_parameters, str):
            prior_parameters = {operation: prior_parameters for operation in operations}
        if not isinstance(prior_parameters, dict) or set(prior_parameters) - set(operations):
            raise ValueError(f"{spec_path}: prior_results_parameter must map operations to declared parameter names")
        for operation, prior_parameter in prior_parameters.items():
            if prior_parameter:
                prior_spec = parameter_catalogue.get(operation, {}).get(prior_parameter)
                if prior_spec is None:
                    raise ValueError(f"{spec_path}: {operation} does not declare prior_results_parameter {prior_parameter!r}")
                if prior_spec.get("cardinality", "one") != "many":
                    raise ValueError(f"{spec_path}: {operation} prior-results parameter must be many-valued")
        capabilities = spec["capabilities"]
        if not isinstance(capabilities, list) or not all(isinstance(item, str) and item for item in capabilities):
            raise ValueError(f"{spec_path}: capabilities must be a list of names")
        if len(set(capabilities)) != len(capabilities):
            raise ValueError(f"{spec_path}: duplicate capability")
        for operation in operations:
            if operation in catalogue:
                raise ValueError(f"duplicate catalogue operation: {operation}")
            parameter_specs = parameter_catalogue.get(operation, {})
            catalogue[operation] = {
                "module_id": spec["module_id"],
                "manifest": manifest_name,
                "package": package,
                "target": target,
                "capabilities": manifest["capabilities"],
                "prior_results_parameter": prior_parameters.get(operation),
                "parameter_specs": parameter_specs,
            }
    (directory / "catalogue.json").write_text(json.dumps(catalogue, indent=2) + "\n")


if __name__ == "__main__":
    main()
