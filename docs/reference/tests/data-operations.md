# Statistics, aggregation and CSV operations

[Tests reference](../tests-reference.md)

These standalone operations are provided by the `thot-test-stats` package on `kvm-alpine` and `kvm-debian`. Every operation is an independent executable action under the standalone CLI contract.

## Shared committed-results input

`stats/regex_extract`, `stats/yaml_extract`, `aggr/select` and `aggr/join` accept repeated `tests` selectors. Each selector must identify an earlier required node on the same platform. The engine creates a version 1 JSON file for the current student and attempt, stages it read-only, and supplies its path as `--results_file`. Assessment authors cannot assign that reserved parameter.

```json
{
  "schema_version": 1,
  "observations": [
    {
      "test_id": "probe",
      "status": "completed",
      "exit_code": 0,
      "stdout": "value: 42\n",
      "stderr": "",
      "stdout_truncated": false,
      "stderr_truncated": false
    }
  ]
}
```

Rows contain only selected committed observations and retain assessment order. The fixture is limited to 16 MiB. Missing, future, uncommitted, cross-student and cross-platform sources are rejected before launch. A selected source must be completed and have complete UTF-8 stdout and stderr; skipped or failed runner outcomes, binary streams and truncated streams stop evaluation. A completed source's nonzero process exit remains ordinary observed data, including 101. Aggregation and CSV outputs place that value in `source_exit_code`; it never becomes the data executable's own process status.

## `stats/regex_extract`

Required parameters: repeated `tests`, `property`, and `regex`. The regex must have a capture group; the first group is extracted. `data_type` defaults to `text` and accepts `number`, `text`, `date` (`YYYY-MM-DD`) and `datetime` (RFC 3339). The selected property must be a scalar string, number or boolean. Unextractable selected rows increment `ignored_count`; invalid expressions, types or extracted values fail the measurement. Numeric types report count, extrema, mean, variance, standard deviation and interpolated percentiles. Text/date/datetime report count, extrema and frequency.

## `stats/yaml_extract`

Required parameters: repeated `tests`, `property`, and `JSONPath`. The property may contain a JSON or YAML document, or already be structured. JSONPath must select exactly one scalar value. `data_type` has the same accepted values and defaults as `stats/regex_extract`.

## `aggr/select`

Required parameter: repeated `tests`. `property` defaults to `exit_code`, `condition` defaults to `==`, and `value` defaults to zero for the default exit-code comparison. Supported comparisons are `==`, `!=`, `<`, `<=`, `>` and `>=`; `contains`, `r'<regex>'` and `json'<JSONPath>'` select text or structured observations. Exactly one match returns a version 1 JSON document with `source_test_id`, `source_exit_code`, `stdout` and `stderr`. The operation process exits 0 because selection completed; the source status remains data. Zero or multiple matches return status 1 with a diagnostic. A selected 101 is recorded in `source_exit_code` and cannot become an infrastructure status.

## `aggr/join`

Required parameter: repeated `tests`. Matching source stdout and stderr are concatenated independently in assessment order, adding a newline between nonempty values where needed. A version 1 JSON document records the joined streams and the ordered source IDs and exit codes. A source's nonzero exit remains in that source list and does not become the join executable's status. Optional `filter_property` and `filter_condition` must be supplied together; `filter_value` supplies the scalar comparison value when required. Regex and JSONPath conditions use the same `r'…'` and `json'…'` forms as selection.

## `import/csv`

Required parameter: `filepath`, bound to an assigned staged file no larger than 16 MiB. Provide exactly one of `external_id` or `delivery_name` to select the matching record. Header names are case-insensitive. Required columns are the chosen identity, `stdout` and `exit_code`; `stderr` is optional. Quoted commas, escaped quotes and embedded line breaks are supported. Empty or duplicate headers, duplicate identities, missing columns, malformed row widths and invalid signed integer exit codes fail validation. The operation returns a version 1 JSON document with the selected source ID, `source_exit_code`, `stdout` and `stderr`; its own process exits 0. CSV exit values stay observed data, including 101.

The operation parses supplied bytes only; it does not consult the assessment's check implementation.
