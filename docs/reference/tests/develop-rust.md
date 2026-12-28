# Develop and integrate an internal Rust test

## Approved standalone interface

For a new internal test, implement the [standalone contract](../tests-reference.md#standalone-cli-contract). Rust is preferred. A normal Rust binary can parse `std::env::args_os` or use a CLI library. Define each `--parameter_name` with its type, permit option-like values, collect repeated values in order and declare supported short flags. Accept the operation as the first positional argument only for a multi-operation binary. Keep stdin free of metadata and expose the same command outside the sandbox.

For the dedicated LF counter below, the target invocation is `thot-test-text --input answer.txt`. Read the supplied file in bounded chunks, write the decimal count and newline directly to stdout, and return 0. Return 2 for an invalid invocation, 3 for unreadable input or 112 for a diagnosed infrastructure I/O failure. Emit diagnostics on stderr. Follow the [mandatory internal exit codes](../tests-reference.md#exit-codes). The agent owns staging containment, stream budgets, attempt identity and manifest verification.

Add the schema to the [standalone contract registry](../../../packaging/native-tests/contracts/standalone-v1.json) and select the interface in the versioned installation catalog for the providers that can dispatch it. The optional `thot_test_sdk::standalone` helpers parse named pairs, report diagnostics, send best-effort progress and create declared outputs. The [output fixture](test-output_fixture.md) uses these helpers and runs directly from a shell. Verify the same program in a shell and through the guest, including an empty file, a path containing spaces, invalid switches and an environment failure. The [migration decision](../../decisions/0016-standalone-test-cli.md) describes the compatibility requirements.

## Current SDK integration during migration

The remaining walkthrough targets the existing SDK interface. Its JSON requests, path restrictions and event protocol apply only to that interface.

[Tests reference](../tests-reference.md) · [External programs](develop-extern.md)

An internal operation is part of a Thot release. The engine resolves a typed contract, the agent verifies the executable, and the module returns observations for checks. This walkthrough adds a hypothetical Alpine operation `text/count_lines`. The snippets require a new build and installation. The existing catalog does not contain this example.

## 1. Define the observation

Accept one required file named `input`. Count LF bytes, including consecutive ones. An empty file yields 0 and a final line without LF adds nothing. Return the decimal count followed by LF. The assessment decides the expected count. Reading the same input again after recovery must produce the same result.

## 2. Add the executable

The [module crate](../../../apps/thot-test-modules/Cargo.toml) disables automatic binary discovery. Add this target to its Cargo manifest. For an operation in an existing binary, extend that binary's dispatcher and package declaration instead.

```toml
[[bin]]
name = "thot-test-text"
path = "src/text.rs"
```

Use the following as `apps/thot-test-modules/src/text.rs`. The generic engine file binding supplies an absolute staged path. This example restricts the reader to the Alpine transfer directory and uses fixed-size reads.

```rust
use serde::Deserialize;
use std::{fs, io::Read, path::PathBuf, process::ExitCode};
use thot_core::native_test::{ModuleError, Observation, TestRequest};
use thot_test_sdk::{TestContext, parameters, serve};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    input: PathBuf,
}

fn main() -> ExitCode {
    serve(run)
}

fn infrastructure(error: std::io::Error) -> ModuleError {
    ModuleError::Infrastructure { message: error.to_string() }
}

fn run(req: &TestRequest, _: &mut TestContext<'_>) -> Result<Observation, ModuleError> {
    if req.operation != "text/count_lines" {
        return Err(ModuleError::InvalidRequest { message: "unknown operation".into() });
    }
    let Input { input } = parameters(req)?;
    let path = input.canonicalize().map_err(infrastructure)?;
    if path != input || !path.starts_with("/work/.thot/inputs")
        || !fs::metadata(&path).map_err(infrastructure)?.is_file()
    {
        return Err(ModuleError::InvalidRequest { message: "invalid input path".into() });
    }
    let mut file = fs::File::open(path).map_err(infrastructure)?;
    let mut buf = [0_u8; 8192];
    let mut count = 0_u64;
    loop {
        let n = file.read(&mut buf).map_err(infrastructure)?;
        if n == 0 { break; }
        count += buf[..n].iter().filter(|&&b| b == b'\n').count() as u64;
    }
    Ok(Observation {
        exit_code: 0,
        stdout: format!("{count}\n"),
        stderr: String::new(),
    })
}
```

Use an observation for a measured negative finding, `InvalidRequest` for malformed inputs and `Infrastructure` for unavailable tools or failed I/O. For mutable input trees, enforce containment at open time too. Avoid reopening paths that untrusted processes can replace.

## 3. Exercise the protocol independently

The [SDK](../../../crates/thot-test-sdk/src/lib.rs) handles framing. Reserve process stdout for its JSON events. Put measured output in `Observation`. Use `ctx.progress("reading")` for short stages and map I/O failures. The [protocol](../../../crates/thot-core/src/native_test.rs) limits requests to 1 MiB and defines a 4,096-event bound. Keep progress sparse and leave room for the terminal event.

After adding the target, run `cargo build -p thot-test-modules --bin thot-test-text`. In an isolated development environment with a readable fixture at the indicated path, pipe this JSON to `target/debug/thot-test-text run`.

```json
{
  "schema_version": 1,
  "key": {"run_id":"demo","unit_id":"fixture","platform_id":"alpine","test_id":"count","repetition":1,"attempt":1},
  "operation": "text/count_lines",
  "parameters": {"input":"/work/.thot/inputs/answer"}
}
```

For input bytes `a\nb\n`, expect a terminal `kind: result` with `observation.exit_code` equal to 0 and `observation.stdout` equal to `"2\n"`. Inspect the event even when the executable exits successfully. The SDK can successfully write a `kind: error` event. In guest execution the SDK also accepts the operation and named `key=JSON` arguments with context on stdin.

## 4. Register the contract in every layer

Add `packaging/native-tests/text.json` alongside the [shipped declarations](../../../packaging/native-tests/).

```json
{
  "module_id": "thot-test-text",
  "package": "thot-test-text",
  "capabilities": [],
  "operations": {"text/count_lines": "input"},
  "parameter_specs": {
    "text/count_lines": {
      "input": {"kind":"file","required":true,"cardinality":"one"}
    }
  },
  "planner_platforms": ["kvm-alpine"],
  "planner_capability": "module.native-args-context/v1",
  "planner_outputs": {
    "text/count_lines": {"exit_code":"integer","stdout":"bytes","stderr":"bytes"}
  }
}
```

1. The value in `operations` identifies the delivery parameter. Use JSON null for an operation without one. The [generator](../../../packaging/native-tests/catalogue.py) skips planner registration if `planner_outputs` lacks the operation. It computes the digest from the staged binary.
2. Extend the operation match in the [core catalog validator](../../../crates/thot-core/src/sandbox_contracts/planning.rs). Use implementation `native`, the capability and package above, `ParameterKind::File` with `Cardinality::One`, and the three output types shown. Update requiredness checks for any optional parameters. Verify provider capabilities and risk declarations.
3. Check [workflow binding](../../../crates/thot-engine/src/planning/workflow.rs) and [native parameter resolution](../../../crates/thot-engine/src/execution.rs). This example uses the generic file path. Add planner rules and execution support for any new binding, lifecycle or retry behavior. The separate binary capture path is specific to Bash. For file artifacts, extend the current boot-only catalog validation, declare ABI v2 output specs, write only under the supplied output directory and test manifest collection and retrieval.
4. If the test runs programs that are not in the clean Alpine or Debian image, list their packages in its [standalone contract](../../../packaging/native-tests/contracts/standalone-v1.json): `"packages": {"alpine": ["nmap"], "debian": ["nmap"]}`. Thot adds them to each run that uses the test. List settings that must be `true` in `required_settings`.
5. Update [packaging](../../../packaging/package.sh) to stage the executable and archive it with `thot-test-text.json`. Update [installation](../../../deploy/install.sh) for expected archive members, executable modes, exact operation IDs, binary verification, installation and removal lists. Check release automation for explicit package lists. Keep generated catalogs in sync by rebuilding them.

## 5. Build and verify the release

From the repository root, after those changes, run the following. The package script generates catalogs and verifies them against the staged binaries.

```sh
make fmt
make lint
make test
make build
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl -p thot-alpine-agent -p thot-test-modules
packaging/package.sh target/release target/x86_64-unknown-linux-musl/release dist
```

Add handler tests for empty input, missing final LF, buffer boundaries, bad paths, unknown parameters and I/O errors. Cover installation and planning with missing or altered binaries, unsupported providers and invalid bindings. Verify the SDK event with a process-level test.

## 6. Use the installed operation

Install the rebuilt release on a [configured KVM test host](../../../deploy/ON_DEMAND.md). In an Alpine assessment, declare `answer: {kind: file}` under `deliveries` and assign a synthetic file in the instance. Add these entries under `platforms[].tests`.

```yaml
- id: fetch
  test: delivery/acquire
  parameters: {delivery: answer}
- id: copy
  test: delivery/transfer
  requires: [{delivery: answer}]
  parameters: {delivery: answer}
- id: count
  test: text/count_lines
  requires: [copy]
  parameters: {input: {delivery: answer}}
```

Add a top-level assessment check for the two-line fixture.

```yaml
checks:
  two-lines:
    tests: [count]
    operation: regex
    parameters: {pattern: '^2\n$'}
```

Run `thot validate`, `thot run`, `thot status --watch` and `thot report`. Confirm the committed stdout and check outcome. Repeat with an unexpected count to confirm that the check can fail while the probe succeeds. Qualify each advertised provider separately.
