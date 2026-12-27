# `test/output_fixture`

[Tests reference and shared settings](../tests-reference.md) · [Implementation](../../../apps/thot-test-modules/src/output_fixture.rs)

This packaged qualification fixture runs on `kvm-alpine` and `kvm-debian`. It writes exactly `size_bytes` bytes of value `0xA5` to the required `fixture.bin` artifact under the attempt output root.

```yaml
- id: fixture
  test: test/output_fixture
  parameters:
    size_bytes: 4096
```

Use a size from 1 through 65,011,712 bytes. The agent supplies `--output_dir`. For a direct run, create an output directory and pass it explicitly.

```sh
out=$(mktemp -d)
thot-test-output-fixture --size_bytes 4096 --output_dir "$out"
sha256sum "$out/fixture.bin"
```

The program exits 0 after writing the file and reports the byte count on stdout. Invalid options, missing values or out-of-range sizes exit 2. A missing output directory, an existing `fixture.bin` or a failed write exits 114. Diagnostics use one YAML document on stderr. The program can send best-effort progress through the optional descriptor and runs with ordinary closed stdin.
