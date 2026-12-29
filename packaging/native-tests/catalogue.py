#!/usr/bin/env python3
# Purpose: Generate release manifests and planner catalogs for native test packages.
# Author: Carlos; created 2026-12-02; last edited 2026-12-13.
"""Build a release catalogue for the native binaries in the staging directory."""
import argparse
import hashlib
import os
import struct
import json
from pathlib import Path

UNAVAILABLE_OPERATIONS = {
    "VirtualBox/import_ova",
    "VirtualBox/start_vm",
    "VirtualBox/stop_vm",
    "VirtualBox/destroy_vm",
}


def verify_inventory():
    """Fail release generation when operation contracts drift from package specs."""
    root = Path(__file__).parent
    registry = json.loads((root / "contracts/standalone-v1.json").read_text())
    package_specs = [json.loads(path.read_text()) for path in sorted(root.glob("*.json"))]
    operations = {
        operation
        for spec in package_specs
        for operation in spec["operations"]
    }
    missing = operations - registry.keys()
    if missing:
        raise ValueError(
            f"package operations missing standalone contracts: {', '.join(sorted(missing))}"
        )
    for spec in package_specs:
        for operation in spec["operations"]:
            contract = registry.get(operation)
            if contract and contract["package"] != spec["package"]:
                raise ValueError(f"{operation}: package spec differs from standalone contract")
    omitted = registry.keys() - operations
    if omitted != UNAVAILABLE_OPERATIONS:
        raise ValueError(
            "standalone contract inventory differs from packaged and unavailable operations: "
            f"unexpected omissions={sorted(omitted - UNAVAILABLE_OPERATIONS)}, "
            f"stale unavailable IDs={sorted(UNAVAILABLE_OPERATIONS - omitted)}"
        )


def digest_file(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def specifications():
    verify_inventory()
    root = Path(__file__).parent
    registry = json.loads((root / "contracts/standalone-v1.json").read_text())
    for spec_path in sorted(root.glob("*.json")):
        spec = json.loads(spec_path.read_text())
        if spec.get("standalone"):
            contracts = {operation: registry[operation] for operation in spec["operations"]}
            for operation, contract in contracts.items():
                if contract["package"] != spec["package"]:
                    raise ValueError(f"{operation}: standalone package differs from the registry")
            spec["parameter_specs"] = {name: contract["parameters"] for name, contract in contracts.items()}
            spec["output_specs"] = {name: contract["output_specs"] for name, contract in contracts.items()}
            spec["contracts"] = contracts
        yield spec


def distribution(directory, version):
    manifests = {}
    catalogue = {}
    for spec in specifications():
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
                "module.standalone-cli" if spec.get("standalone") else "module.native-args-context",
                *spec["capabilities"],
            ]
        ]
        if not spec.get("standalone") and any(spec.get("output_specs", {}).values()):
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
                **({"interface": spec["contracts"][operation]["interface"]} if spec.get("standalone") else {}),
            }
    return {**manifests, "catalogue.json": catalogue}


def plan_catalogs(directory, version):
    """Build provider and operation planner catalogs from shared package declarations.

    Args:
        directory: Staging directory containing provider, agent, engine, and module binaries.
        version: Build identity assigned to each staged executable.

    Returns:
        A mapping of planner catalog filenames to their versioned JSON documents.
    """
    def binary(package):
        """Return the verified staged binary identity for one package.

        Args:
            package: Executable package filename in the staging directory.

        Returns:
            Catalog package, build, and SHA-256 identity fields.
        """
        path = directory / package
        if path.is_symlink() or not path.is_file() or not os.access(path, os.X_OK):
            raise ValueError(f"{package}: expected a regular executable")
        return {"package": package, "build": version,
                "sha256": digest_file(path)}

    provider = binary("thot")
    engine = binary("thot-engine")
    platform_declarations = {
        "kvm-alpine": {
            "agent": binary("thot-alpine-agent"),
            "capabilities": ["delivery.acquire/v1", "delivery.release/v1", "delivery.transfer/v1", "module.native-args-context/v1", "module.native-args-context/v2", "module.standalone-cli/v1", "network.tcp-connect/v1", "network.http-request/v1"],
            "risks": [{"id": "student-network", "when": "student_network_allowed"}, {"id": "student-internet", "when": "student_internet_allowed"}],
        },
        "kvm-debian": {
            "agent": binary("thot-debian-agent"),
            "capabilities": ["delivery.acquire/v1", "delivery.release/v1", "delivery.transfer/v1", "virtiofs.input/v1", "module.native-args-context/v1", "module.native-args-context/v2", "module.standalone-cli/v1", "network.tcp-connect/v1", "network.http-request/v1"],
            "risks": [{"id": "student-network", "when": "student_network_allowed"}, {"id": "student-internet", "when": "student_internet_allowed"}],
        },
        # The same static agent works directly on the computer. The professor gets a warning
        # instead of the approval of network risks: the tests use the network of the computer.
        "local": {
            "agent": binary("thot-debian-agent"),
            "capabilities": ["delivery.acquire/v1", "delivery.release/v1", "delivery.transfer/v1", "module.native-args-context/v1", "module.native-args-context/v2", "module.standalone-cli/v1", "network.tcp-connect/v1", "network.http-request/v1"],
            "risks": [],
        },
    }
    operations = {}

    def declare(operation, parameters, outputs, implementations, output_specs=None):
        """Merge a provider implementation into a shared operation contract.

        Args:
            operation: Stable operation ID.
            parameters: Typed parameter contract shared by implementations.
            outputs: Output roles shared by implementations.
            implementations: Provider-keyed implementation identities to add.
            output_specs: Bounded guest files declared for this operation.
        """
        current = operations.get(operation)
        output_specs = output_specs or []
        contract = {"id": operation, "parameters": parameters, "outputs": outputs,
                    "output_specs": output_specs, "risks": [], "implementations": implementations}
        if current is None:
            operations[operation] = contract
            return
        if current["parameters"] != parameters or current["outputs"] != outputs or current["output_specs"] != output_specs:
            raise ValueError(f"{operation}: planner contracts differ across implementations")
        duplicate_providers = current["implementations"].keys() & implementations.keys()
        if duplicate_providers:
            raise ValueError(
                f"{operation}: duplicate implementations for {', '.join(sorted(duplicate_providers))}"
            )
        current["implementations"].update(implementations)

    # Engine-owned delivery operations use the same release declarations and may
    # later gain provider implementations without duplicating their input contract.
    for operation, outputs in (("delivery/acquire", {"availability": "delivery"}),
                               ("delivery/transfer", {"staged_file": "file"}),
                               ("delivery/release", {"released": "delivery"})):
        implementations = {
            platform_id: {"implementation": "engine", "capability": operation.replace("/", ".") + "/v1",
                          "abi": 1, "binary": provider}
            for platform_id in platform_declarations
        }
        declare(operation, {"delivery": {"kind": "delivery_id", "cardinality": "one", "required": True}}, outputs, implementations)

    # Native planner declarations come from the same package specifications used
    # to produce module manifests; packages without planner metadata remain SDK-only.
    for spec in specifications():
        package = spec["package"]
        module_binary = binary(package)
        for operation in spec["operations"]:
            if spec.get("standalone"):
                contract = spec["contracts"][operation]
                implementations = {
                    provider_id: {"implementation": "native", "capability": contract["capability"],
                                  "abi": 1, "binary": module_binary}
                    for provider_id in contract["providers"] if provider_id in platform_declarations
                }
                if not implementations:
                    raise ValueError(f"{operation}: standalone operation has no packaged provider")
                declare(operation, contract["parameters"],
                        {"exit_code": "integer", "stdout": "bytes", "stderr": "bytes"},
                        implementations, contract["output_specs"])
                operations[operation].update(interface=contract["interface"], risks=contract["risks"],
                                             flags=contract.get("flags", []),
                                             packages=contract.get("packages", {}),
                                             required_settings=contract.get("required_settings", []),
                                             incompatible=contract.get("incompatible", {}),
                                             notes=contract.get("notes", {}))
                continue
            if operation not in spec.get("planner_outputs", {}):
                continue
            parameters = spec.get("parameter_specs", {}).get(operation, {})
            operation_capability = spec.get("planner_capabilities", {}).get(
                operation, spec.get("planner_capability", "module.native-args-context/v1"))
            implementations = {
                platform_id: {"implementation": "native",
                              "capability": operation_capability,
                              "abi": 1, "binary": module_binary}
                for platform_id in spec.get("planner_platforms", ["kvm-alpine"])
                if platform_id in platform_declarations
            }
            if not implementations:
                raise ValueError(f"{operation}: no declared platform has a planner implementation")
            declare(operation, parameters, spec["planner_outputs"][operation], implementations,
                    spec.get("output_specs", {}).get(operation, []))

    entries = list(operations.values())
    return {
        "tests.json": {"schema_version": 1, "entries": entries},
        "platforms.json": {"schema_version": 1, "entries": [
            {"id": platform_id, "provider": provider, "agent": platform["agent"], "engine": engine,
             "capabilities": platform["capabilities"], "risks": platform["risks"]}
            for platform_id, platform in platform_declarations.items()
        ]},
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
