#!/usr/bin/env python3
"""Build a release catalogue for the native binaries in the staging directory."""
import argparse
import hashlib
import os
import struct
import json
from pathlib import Path


def digest_file(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def distribution(directory, version):
    manifests = {}
    catalogue = {}
    for spec_path in sorted(Path(__file__).parent.glob("*.json")):
        spec = json.loads(spec_path.read_text())
        package = spec["package"]
        manifest_name = f"{package}.json"
        path = directory / package
        if path.is_symlink() or not path.is_file() or not os.access(path, os.X_OK):
            raise ValueError(f"{package}: expected a regular executable")
        with path.open("rb") as binary:
            header = binary.read(64)
            if (len(header) != 64 or header[:7] != b"\x7fELF\x02\x01\x01"
                    or struct.unpack_from("<HH", header, 16)[0] not in (2, 3)
                    or struct.unpack_from("<H", header, 18)[0] != 62):
                raise ValueError(f"{package}: expected a Linux x86-64 ELF executable")
            binary.seek(0)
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
        if manifest_name in manifests:
            raise ValueError(f"duplicate module package: {package}")
        manifests[manifest_name] = manifest
        operations = spec["operations"]
        for field in ("parameter_specs", "output_specs", "prior_results_parameters"):
            if spec.get(field, {}).keys() - operations.keys():
                raise ValueError(f"{package}: {field} references an unknown operation")
        for operation, parameter in spec["operations"].items():
            if operation in catalogue:
                raise ValueError(f"duplicate catalogue operation: {operation}")
            parameters = spec.get("parameter_specs", {}).get(operation, {})
            prior = spec.get("prior_results_parameters", {}).get(operation)
            if parameter is not None and parameters.get(parameter, {}).get("kind") not in ("file", "directory"):
                raise ValueError(f"{operation}: delivery parameter must declare a file or directory")
            if prior is not None and parameters.get(prior, {}).get("kind") != "text":
                raise ValueError(f"{operation}: prior results selector must declare text")
            catalogue[operation] = {
                "manifest": manifest_name,
                "package": package,
                "delivery_parameter": parameter,
                "prior_results_parameter": spec.get("prior_results_parameters", {}).get(operation),
                "parameter_specs": spec.get("parameter_specs", {}).get(operation, {}),
                "output_specs": spec.get("output_specs", {}).get(operation, []),
            }
    return {**manifests, "catalogue.json": catalogue}


def plan_catalogs(directory, version):
    def binary(package):
        path = directory / package
        if path.is_symlink() or not path.is_file() or not os.access(path, os.X_OK):
            raise ValueError(f"{package}: expected a regular executable")
        return {"package": package, "build": version,
                "sha256": digest_file(path)}

    provider = binary("thot")
    agent = binary("thot-alpine-agent")
    engine = binary("thot-engine")
    bash = binary("thot-test-bash")
    entries = []
    for operation in ("delivery/acquire", "delivery/transfer", "bash/run"):
        native = operation == "bash/run"
        parameters = {
            "script": {"kind": "file", "cardinality": "one", "required": True},
            "args": {"kind": "text", "cardinality": "many", "required": True},
        } if native else {
            "delivery": {"kind": "delivery_id", "cardinality": "one", "required": True},
        }
        entries.append({
            "id": operation, "implementation": "native" if native else "engine",
            "platform": "kvm-alpine", "abi": 1,
            "capability": "module.native-args-context/v1" if native else operation.replace("/", ".") + "/v1",
            "binary": bash if native else provider, "parameters": parameters,
            "outputs": {"exit_code": "integer", "stdout": "bytes", "stderr": "bytes"} if native else
                       ({"availability": "delivery"} if operation.endswith("acquire") else {"staged_file": "file"}),
            "risks": [],
        })
    return {
        "tests.json": {"schema_version": 1, "entries": entries},
        "platforms.json": {"schema_version": 1, "entries": [{
            "id": "kvm-alpine", "provider": provider, "agent": agent, "engine": engine,
            "capabilities": ["delivery.acquire/v1", "delivery.transfer/v1", "module.native-args-context/v1"],
            "risks": [{"id": "student-network", "when": "student_network_allowed"}],
        }]},
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("version")
    parser.add_argument("--verify", action="store_true")
    args = parser.parse_args()
    version = args.version.removeprefix("v")
    generated = distribution(args.directory, version)
    generated.update(plan_catalogs(args.directory, version))
    for name, expected in generated.items():
        path = args.directory / name
        if args.verify:
            if path.is_symlink() or json.loads(path.read_text()) != expected:
                raise ValueError(f"{name}: staged metadata differs from the release declarations or executable bytes")
        else:
            path.write_text(json.dumps(expected, indent=2) + "\n")


if __name__ == "__main__":
    main()
