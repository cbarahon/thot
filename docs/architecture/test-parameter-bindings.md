# Native test parameter binding

Sandbox projects use operation manifests to describe the parameters accepted by reusable native tests. In the current Alpine implementation these declarations are packaged in `packaging/native-tests/*.json`, emitted into the installed `catalogue.json`, and read by the runner before execution.

## Schema and compatibility

`thot.dev/v4` treats a complete string selector beginning at the `$.student` root as a binding for a parameter whose operation declares its type. Examples:

```yaml
parameters:
  url: "$.student.website_url"
  document: "$.student.pdf[0]"
  report: "$.student.pdf[?@.name == 'final.pdf']"
```

The selector must occupy the whole value. Interpolation such as `https://host/$.student.id` is a literal. Member names can use JSONPath bracket notation, for example `$.student['website-url']`. The engine parses and evaluates the existing `serde_json_path` grammar; it does not evaluate returned values a second time.

For an ordinary string beginning with the reserved selector prefix, use the explicit literal form:

```yaml
parameters:
  query: {literal: "$.student.name"}
```

`thot.dev/v2` and `thot.dev/v3` keep all parameter values literal. A parameter declared as `query` (including `stats/yaml_extract`'s JSONPath argument) also stays literal in v4, even if it starts with `$.student`. This allows a query expression to be passed as data while ordinary value parameters use selectors.

## Operation declarations

Each operation declares a map of parameter specs. A spec contains:

- `kind`: `any`, `text`, `url`, `account`, `file`, `directory`, `query`, `integer`, or `boolean`;
- `cardinality`: `one` (default) or `many`;
- `required` and optional `default`;
- optional `max_bytes` for bounded file/string values.

For example:

```json
{
  "parameter_specs": {
    "libvirt/import_ova": {
      "ova": {"kind":"file", "cardinality":"one", "required":true, "max_bytes":21474836480},
      "name": {"kind":"text", "cardinality":"one", "required":true}
    }
  }
}
```

The native catalogue compiler copies each operation's declaration into its installed catalogue entry. Project validation checks operation and parameter names and parses selectors. Before provisioning a student's VM, the runner binds values for tests eligible for that student. A selector with no matches is omitted from the test invocation, allowing the operation to report a missing input. Multiple scalar matches leave the affected test and grade pending for review; independent tests and other students continue. Tests that require the affected test remain pending. A many-valued parameter preserves JSONPath match and list order. Selected file resources are checked against declared size limits using the inventory metadata available to the assignment.

`thot config show --effective` prints an `effective test parameter plan` with each configured literal or selector and the operation spec. Runtime binding errors identify the test and parameter. Binding origin is retained in `BoundValue` for normalized planning and diagnostics.

## Current boundary

Assignment-selected local and Drive files are frozen into private, content-addressed `InputLease`s; protocol 4 can publish selected assignments through unit-scoped virtiofs shares. File selectors are resolved against the student’s assigned resources and only selected inputs are staged. Virtiofs remains disabled by default.

## Earlier test results

A v4 parameter declared by a native operation or an extern can read an earlier
test's result in the same platform and student run. The runner resolves this
binding immediately before launch, after applying `requires`.

```yaml
parameters:
  partition_number:
    from_result:
      test: inventory
      field: "$.stdout"
      jsonpath: '$.partitions[?(@.os_hint == "arch")].partition_number'
```

`field` selects from the normalized observation, which includes `stdout`,
`stderr`, and `exit_code`. Use `jsonpath` to decode a selected JSON or YAML
text field, or `regex` with an optional numeric `group` (default 0, the whole
match) to extract text. Omit both to bind the field directly. Captures for an
integer parameter must parse as integers. A completed source can supply
diagnostics after a nonzero exit. Add `requires` when the consumer also needs
the source to pass.

Selections must satisfy the destination type, cardinality, and size limit.
Many-valued parameters preserve match order. By default, no matches leave the
consumer pending. Set `on_missing: skip` for an optional consumer. Unavailable
or truncated observations, invalid output, and invalid destination values leave
the consumer pending. Other tests can continue. The effective plan shows the
binding before a run, and attempt evidence records the source, field, and
extractor. Result bindings accept value parameters. Files and directories use
the staged input bindings described above.
