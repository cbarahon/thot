# Developing native test modules

For new standalone tests follow the [approved CLI](../reference/tests-reference.md#standalone-cli-contract), [Rust guide](../reference/tests/develop-rust.md) or [external guide](../reference/tests/develop-extern.md). Declare short switches, accept `--parameter_name value` pairs, capture observations through standard streams and follow the [exit-code table](../reference/tests-reference.md#exit-codes). The SDK is optional under that contract.

## Existing SDK interface

The instructions below describe the current release while standalone dispatch is pending.

A native test module is a Linux x86-64 executable invoked by the Alpine agent.
Its operation receives a typed request and returns an observation or a module
error. The release pins each module executable by SHA-256 and declares its
operations, parameters, capabilities and optional output files in a catalogue.

## Implement an operation

1. Add an executable under `apps/thot-test-modules/src` and declare its `[[bin]]`
   in that crate's `Cargo.toml`. Use `thot_test_sdk::serve` and a handler taking
   `&TestRequest` and `&mut TestContext`; see the [disk dispatcher](../../apps/thot-test-modules/src/disk.rs). Match `request.operation`, validate parameters, and return an
   `Observation` with exit code, stdout and stderr. Return `ModuleError` for
   invalid requests or infrastructure errors. Progress events can be emitted
   through the context.
2. Add a specification in `packaging/native-tests/` declaring the package,
   module ID, capabilities, operations and parameter specs. Declare file and
   directory limits, cardinality, defaults and required output files where
   applicable. Use existing JSON files as examples.
3. Add the executable and generated manifest to the package and installation
   lists in `.github/workflows/release.yml` and `deploy/install.sh`. The
   catalogue generator hashes executable bytes and validates the package and
   declarations; it rejects missing packages and non-Linux-x86-64 ELF files.
4. Add focused tests for the handler and its contract. Build the guest target
   with `cargo build --release --target x86_64-unknown-linux-musl -p
   thot-test-modules`. Generate and verify a staged catalogue with
   `python3 packaging/native-tests/catalogue.py RELEASE_DIR vX.Y.Z` followed by
   the same command with `--verify`.
5. Provide an example project and prepare any guest dependencies or services
   the operation needs. Capabilities in a manifest do not install those tools.
   Verify the operation in the target sandbox before claiming platform support.

The SDK accepts the request formats implemented in `thot-test-sdk/src/lib.rs`
and emits JSON events. Use declared output paths under the supplied output
directory; the SDK validates output files and creates the output manifest for
ABI v2. See `thot-core/src/native_test.rs` for the request, event and error
contracts and `apps/thot-test-modules/src/` for the shipped implementations.
Do not put credentials in project examples or logs.
