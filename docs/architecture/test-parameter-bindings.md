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

The native catalogue compiler copies each operation's declaration into its installed catalogue entry. Project validation checks operation and parameter names and parses selectors. Before provisioning a student's VM, the runner binds values for tests eligible for that student. A scalar parameter must resolve to one value; an absent required selector or multiple scalar matches is a configuration/binding error. A many-valued parameter preserves JSONPath match and list order. Selected file resources are checked against declared size limits using the inventory metadata available to the assignment.

`thot config show --effective` prints an `effective test parameter plan` with each configured literal or selector and the operation spec. Runtime binding errors identify the test and parameter. Binding origin is retained in `BoundValue` for normalized planning and diagnostics.

## Current boundary

This is the Sprint 3 parameter-compiler layer plus Sprint 4 host intake. Assignment-selected local and Drive files are frozen into a private, content-addressed `InputLease`; Drive IDs/revisions and deterministic directory manifests remain available as host-side provenance. The Alpine runner still stages these assignment-driven inputs over VSOCK through the existing `delivery_parameter` adapter. It does not yet turn an arbitrary JSONPath file binding into an acquired lease or publish leases through virtiofs; those are later migration steps. An operation declaring `kind: file` does not by itself grant guest filesystem access.
