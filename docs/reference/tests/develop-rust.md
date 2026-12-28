# Add an internal test in Rust

[Tests reference](../tests-reference.md) · [Test in any language](develop-extern.md)

An internal test is part of Thot and can be used in every project. If the test is only for your project, [write it in any language](develop-extern.md) instead: it is much shorter.

This page adds `text/count_lines`, an example that does not exist in Thot. For a real, complete one, read [`test/output_fixture`](test-output_fixture.md): its [program](../../../apps/thot-test-modules/src/output_fixture.rs) and its [declaration](../../../packaging/native-tests/output-fixture.json).

## 1. Write the program

An internal test follows the [same rules](../tests-reference.md#standalone-cli-contract) as any other: arguments, output and exit code. Create `apps/thot-test-modules/src/text.rs`:

```rust
use std::{fs::File, io::Read, process::ExitCode};
use thot_test_sdk::standalone;

fn main() -> ExitCode {
    // A crash ends with code 115, so it never costs points to the student.
    standalone::guard(run)
}

fn run() -> ExitCode {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let options = match standalone::named(&args, &["input"]) {
        Ok(options) => options,
        Err(error) => {
            standalone::diagnostic("invalid_invocation", error);
            return standalone::invalid_invocation();
        }
    };
    let counted = standalone::one(&options, "input")
        .and_then(|path| count_lines(path).map_err(|error| error.to_string()));
    match counted {
        Ok(count) => {
            println!("{count}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            standalone::diagnostic("unreadable_input", error);
            ExitCode::from(3)
        }
    }
}

/// Count the line breaks of a file without loading it in memory.
fn count_lines(path: &str) -> std::io::Result<usize> {
    let mut file = File::open(path)?;
    let mut buffer = [0; 8192];
    let mut count = 0;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok(count);
        }
        count += buffer[..read].iter().filter(|byte| **byte == b'\n').count();
    }
}
```

Add the program to `apps/thot-test-modules/Cargo.toml`:

```toml
[[bin]]
name = "thot-test-text"
path = "src/text.rs"
```

Try it: `cargo run -p thot-test-modules --bin thot-test-text -- --input README.md`.

- Use the [assigned exit codes](../tests-reference.md#exit-codes). They are mandatory for internal tests.
- A result that is bad for the student, such as an unexpected number, is still code 0.
- Prefer a library to reading the output of another program ([ADR 0007](../../decisions/0007-native-tests-prefer-apis-over-cli.md)).

## 2. Declare it

**The program,** in a new file `packaging/native-tests/text.json`:

```json
{
  "module_id": "thot-test-text",
  "package": "thot-test-text",
  "capabilities": [],
  "operations": {"text/count_lines": null},
  "standalone": true
}
```

**The operation,** as a new entry in [`contracts/standalone-v1.json`](../../../packaging/native-tests/contracts/standalone-v1.json):

```json
"text/count_lines": {
  "capability": "module.standalone-cli/v1",
  "interface": "single_v1",
  "output_specs": [],
  "package": "thot-test-text",
  "parameters": {"input": {"kind": "file", "required": true}},
  "providers": ["kvm-alpine", "kvm-debian"],
  "risks": []
}
```

| Field | Use |
| --- | --- |
| `interface` | `single_v1` if the program has one operation. `multi_v1` if it has several: Thot then sends the operation as the first argument |
| `packages` | Programs that the test needs and the clean image does not have, for example `{"alpine": ["nmap"], "debian": ["nmap"]}`. Thot installs them when the test is used |
| `required_settings` | Settings that must be `true` |
| `output_specs` | Files that the test saves in `--output_dir` |
| `risks` | Reasons to ask for the professor's approval |

## 3. Include it in the package

The list of programs is written in two files. Look for `thot-test-output-fixture` and `test/output_fixture`, and add the new names next to **each** one:

- [`packaging/package.sh`](../../../packaging/package.sh)
- [`deploy/install.sh`](../../../deploy/install.sh), which refuses a package with an unknown file or operation

## 4. Test and document it

1. Add tests of the program: right input, empty file, missing file and wrong arguments. [`output_fixture_cli.rs`](../../../apps/thot-test-modules/tests/output_fixture_cli.rs) is an example.
2. Add the program to the list in [`crash.rs`](../../../apps/thot-test-modules/tests/crash.rs), which checks code 115.
3. Run `make fmt` and `make check`.
4. [Install a local build](../../development-and-operations.md#install-a-local-build) and use the test in a small project, on every platform that you declared.
5. Add a page here and a row in the [tests reference](../tests-reference.md).
