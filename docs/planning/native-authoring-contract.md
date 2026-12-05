# Native test authoring contract

Each test has an ID and one `test` reference. Use the catalogue operation name or `extern/` followed by an instructor-relative path. Optional fields are `parameters`, `requires` and a positive `timeout_seconds`. Dependencies name earlier tests in the same platform. Use a predicate dependency with `test` and `JSONPath` when scheduling needs to inspect an observation. Checks and rubrics live outside tests.

An operation definition owns the parameter types, cardinality, defaults, required capabilities and output roles. A bare string starting with `$.student` denotes a binding. Use `{literal: value}` to preserve an otherwise ambiguous literal. The planner will interpret the wrapper before type validation. The parser preserves the value for that step.

The student object joins canonical identity fields, custom roster columns and reviewed assignment resources. Identity keys are reserved. Conflicting roster and assignment values, and duplicate assignment resource keys, are errors. Blank CSV cells are absent. A null or empty value supplies no required scalar or file. A single-valued parameter rejects multiple matches. Many-valued inputs preserve list order. Use arrays for inputs whose ordering matters.

The mixed fixture resolves `import.ova` to `demo.ova` and `document.pdf` to `report.pdf`. The two files require independent read-only projections. The document invocation receives the website and account as scalars and the literal label `$.example`. Neither scalar grants network access.

The `project.authoring.yaml` examples are declaration fixtures. The existing runnable project files serve the current loader until work package 2 connects the new planner. VM Activity networking, the archive and grading migration remain deployment gates tracked in the inventory.

- [Mixed project](../../examples/sandbox-contracts/project.authoring.yaml)
- [CSV roster](../../examples/sandbox-contracts/student-bindings.csv)
- [Assignment fixture](../../examples/sandbox-contracts/student-bindings.assignments.yaml)
- [Operation inventory](native-operation-inventory.md)
