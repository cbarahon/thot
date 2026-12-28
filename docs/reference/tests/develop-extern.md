# Write a test in any language

[Tests reference](../tests-reference.md) · [All the fields of `extern`](extern.md) · [Internal test in Rust](develop-rust.md)

This page adds a test to one project. The test counts the lines of a submitted file. You need no knowledge of how Thot works inside: a test is a program that receives arguments, prints a result and ends with an exit code.

**A test measures; it does not grade.** Print the number of lines, also when it is wrong. A check in the assessment decides whether it is right.

## 1. Write the program

Save it as `definition/extern/count-lines` in the project:

```python
#!/usr/bin/env python3
import sys, traceback

def main(args):
    if len(args) != 2 or args[0] != "--input":
        print("usage: count-lines --input FILE", file=sys.stderr)
        return 2
    try:
        with open(args[1], "rb") as source:
            count = sum(chunk.count(b"\n") for chunk in iter(lambda: source.read(65536), b""))
    except OSError as error:
        print(f"cannot read the file: {error}", file=sys.stderr)
        return 3
    print(count)
    return 0

if __name__ == "__main__":
    try:
        code = main(sys.argv[1:])
    except Exception:
        traceback.print_exc()  # Goes to stderr, which Thot saves.
        code = 115
    sys.exit(code)
```

| Channel | Use |
| --- | --- |
| Arguments | Thot sends each parameter as `--name value` |
| Standard output | The result. Text or JSON are the easiest to check |
| Standard error | The reason of a problem |
| Exit code | 0 when the measurement was made. See [all the codes](../tests-reference.md#exit-codes) |
| Standard input | Empty. Never ask questions |

**Return 115 if the program crashes,** as in the example. Python returns 1 when it crashes, and Thot judges 1 as an ordinary result, so the student would lose points for a defect of the test. In Rust, `thot_test_sdk::standalone::guard` does the same.

## 2. Try it on your computer

```sh
chmod 755 definition/extern/count-lines
printf 'a\nb\n' > '/tmp/two lines'
definition/extern/count-lines --input '/tmp/two lines'   # prints 2
definition/extern/count-lines --input /tmp/missing       # exit code 3
```

Also try an empty file, a large one and one that is not text.

## 3. Use it in the assessment

```yaml
schema_version: thot.assessment/v1
deliveries:
  answer: {kind: file}
extern:
  count-lines:
    path: definition/extern/count-lines
    parameters:
      input: {kind: file, required: true}
platforms:
  - id: lab
    profile: alpine
    platform:
      preparation: {packages: [python3]}
    tests:
      - {id: fetch, test: delivery/acquire, parameters: {delivery: answer}}
      - {id: copy, test: delivery/transfer, requires: [{delivery: answer}], parameters: {delivery: answer}}
      - {id: count, test: extern/count-lines, requires: [copy], parameters: {input: {delivery: answer}}}
checks:
  three-lines:
    tests: [count]
    operation: regex
    parameters: {pattern: '^3\s*$'}
rubrics:
  content: {criteria: [{input: three-lines}]}
grades:
  final: {rubrics: [content]}
```

- **`packages`** installs what your program needs in the VM. Thot cannot know it for your own programs.
- `thot validate` checks the declaration but does not run the program.
- Before the exam, run the assessment with one right and one wrong submission.

## Rules for a reliable test

- **It must be possible to repeat it.** After an interruption, Thot runs the test again from the beginning in a new VM.
- Do not change the submission, and do not use files outside the arguments.
- To save files, such as screenshots, declare [`outputs`](extern.md#declaration-fields). Thot adds `--output_dir FOLDER`; write them there.
- A compiled program must be for Linux x86-64 and is safest without shared libraries, because Alpine does not have the usual ones.
- Pass passwords neither in arguments nor in output: Thot saves both.
