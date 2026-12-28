# Develop an external test in any language

## Approved standalone interface

Use the [same CLI as internal tests](../tests-reference.md#standalone-cli-contract). Declare parameters and supported short switches under `extern.<id>`. The workflow supplies `parameters` and selects `flags` on each invocation. A dedicated program receives `--input PATH` directly. It can be written in any language. Capture results on stdout, diagnostics on stderr and follow the [recommended exit codes](../tests-reference.md#exit-codes) so the instructor can investigate probable infrastructure failures.

For example, to adapt the Python program below, replace its argument-count condition with `if len(args) != 2 or args[0] != "--input":` and open `args[1]`. Run `./count-lines --input "$PWD/two lines"`. This accepts filenames beginning with a dash. For additional switches, implement only those explicitly declared and test each both present and absent. With standalone dispatch, the agent invokes the verified program directly and collects its streams and declared artifacts.

## Report a crash

An unexpected error in your program must not cost points to the student. Python returns 1 when it crashes, and Thot judges 1 as an ordinary result. Catch the error and return 115, which means that the test crashed:

```python
import sys, traceback

if __name__ == "__main__":
    try:
        code = main(sys.argv[1:])
    except Exception:
        traceback.print_exc()  # Goes to stderr, which Thot saves.
        code = 115
    sys.exit(code)
```

In Rust, `thot_test_sdk::standalone::guard` does the same. Without it, a crash returns 101, which Thot reads as a missing program.

## Legacy SDK integration

[Tests reference](../tests-reference.md) · [External configuration and status](extern.md) · [Rust integration](develop-rust.md)

A standalone test can be a shell script, Python program or compiled executable. Keep its measurement logic independent of Thot so you can test it with ordinary files. Use a project declaration under `extern/<id>` for standalone programs. The SDK adapter below applies to frozen plans that selected the legacy interface. The following example describes a release integration for a team that can build Thot.

## 1. Choose a small command-line interface

For this example, define `count-lines INPUT` as follows. These conventions belong to the example adapter. A future general external runner may use different arguments.

| Channel | Contract |
| --- | --- |
| First argument | Absolute path to a verified regular file in the guest. Treat it as read-only. |
| Standard input | Closed. No prompts. |
| Standard output | One decimal count of LF bytes followed by a newline. No banners. |
| Standard error | Short diagnostic on failure. No credentials or file contents. |
| Process exit | 0 for a count, 2 for incorrect arguments, 3 for unreadable input. |

An unexpected count is still a valid observation. Apply the expected value in the assessment check. A probe that detects malformed student data can reserve a separate exit code for that finding.

## 2. Implement and exercise the program

Here is a standalone Python 3 implementation. A shell or compiled program can implement the same contract. The program reads bounded chunks and makes no persistent changes.

```python
#!/usr/bin/env python3
import sys

def main(args):
    if len(args) != 1:
        print("expected one input file", file=sys.stderr)
        return 2
    try:
        with open(args[0], "rb") as source:
            count = sum(chunk.count(b"\n")
                        for chunk in iter(lambda: source.read(65536), b""))
    except OSError:
        print("cannot read staged input", file=sys.stderr)
        return 3
    print(count)
    return 0

if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
```

Save the example as `count-lines` in a scratch directory. Run these commands there with synthetic inputs.

```sh
chmod 755 count-lines
printf 'a\nb\n' > 'two lines'
./count-lines "$PWD/two lines"
printf 'a\nb' > partial
./count-lines "$PWD/partial"
./count-lines /dev/null
./count-lines
echo "$?"
./count-lines "$PWD/missing"
echo "$?"
```

Expect counts 2, 1 and 0, then exit codes 2 and 3. The direct `/dev/null` call exercises an empty stream. Use an empty regular file for the guest adapter. Also test a large file, non-UTF-8 content and repeated execution.

## 3. Make the program available in the guest

For Alpine, include `python3` in the platform preparation packages and retain any other required packages. One way to distribute a short script is to embed its complete source in a preparation script using a quoted here-document. That script creates `/usr/local/bin/count-lines` with mode 0755, owned by the provisioning account and protected against modification by the test user. Pin the **preparation script** with `sha256sum` after embedding the source. A sibling file on the host is not automatically copied into the guest.

The following fragment belongs under the platform entry. Replace the placeholder with the actual 64 hexadecimal digits before validation.

```yaml
platform:
  preparation:
    packages: [bash, python3]
    scripts:
      - path: definition/extern/preparation/install-count-lines.sh
        sha256: "<digest-of-complete-preparation-script>"
        timeout_seconds: 180
```

For a compiled tool, supply a compatible Linux x86-64 build and any shared libraries. Verify the executable, interpreter and permissions in the prepared guest. Preparation runs before student tests. Never embed actual submissions or credentials in the template.

## 4. Bridge the program to Thot

Follow the [Rust walkthrough](develop-rust.md) for the `text/count_lines` target, parameter contract and deployment. Use the same input validation. Replace the in-process counting loop with a child-process adapter. Install only one implementation for this operation on the provider.

1. Launch the fixed executable with `Command::new("/usr/local/bin/count-lines").arg(&path)`. Pass arguments separately, clear inherited environment variables, set `PATH=/usr/bin:/bin` for the shebang, and use null stdin. Never interpolate a student path into shell source.
2. Pipe both streams and drain them concurrently. For this interface, retain at most 32 bytes of stdout and 4 KiB of stderr, draining excess bytes to avoid deadlock. Reject oversized or malformed counts. Set a deadline within the attempt budget, terminate the process group on timeout and reap it. The [Bash module](../../../apps/thot-test-modules/src/bash.rs) demonstrates concurrent draining and process cleanup.
3. On success, validate the decimal line and return it through `Observation.stdout` with exit 0. Convert a bad adapter invocation or missing staged input to a diagnostic infrastructure error. For other programs preserve exit codes that represent measured student behavior. Keep the child's streams separate from SDK event output.
4. Register and package the adapter as described in the [registration steps](develop-rust.md#4-register-the-contract-in-every-layer). A Python script alone will fail the release generator's ELF validation. The adapter is the packaged ELF binary. Its guest dependency comes from preparation.
5. Use the [example workflow and check](develop-rust.md#6-use-the-installed-operation) with `test: text/count_lines`. Confirm that a wrong count fails the check, a missing interpreter produces an infrastructure error, and a repeated attempt gives the same evidence. Validate and run on the intended provider.

## 5. Project-defined external programs

The general runner is implemented for `extern/<id>`. The planner confines each declared path to `definition/extern/`, refuses symlinks and non-executable files, checks an optional SHA-256 pin, and freezes the payload bytes and typed interface. The engine transfers only the declared payload in its sealed offer. The guest verifies the offered digest again before making the executable read-only and launching it. Project payloads are never invoked by host-side validation.

Use the [external declaration reference](extern.md) and the runnable [Alpine migration fixture](../../../examples/kvm-alpine-poc/definition/assessment.yaml). Interpreter packages belong in platform preparation. Shell scripts use their shebang directly; Python programs require Python in the guest. Compiled Linux x86-64 programs execute directly and do not need the native module manifest or a Rust adapter.

The agent preserves raw streams and process status, enforces the frozen wall and stream limits, and verifies declared output files and directories. A [reserved exit code](../tests-reference.md#reserved-infrastructure-codes) leaves the results pending; checks judge any other code. File and local directory deliveries are supported with transfer input mode. Directory archives are bounded, digest-verified and extracted read-only in the guest. Drive directory acquisition and artifact-to-input bindings remain pending. See the [synthetic binding fixture](../../../examples/sandbox-contracts/extern/tests/binding-fixture.sh) for an executable that makes argument boundaries observable.
