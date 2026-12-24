# Instructor test assets

The v1 standalone workflow is in [`definition/assessment.yaml`](../../definition/assessment.yaml). It declares syntax, direct sum and former module-entrypoint executables under `extern.<id>`, binds the transferred student script as `--script PATH`, and puts expected output comparisons in assessment checks. The scripts under `definition/extern/` use the named CLI.

The `extern/modules/sum-check/manifest.json` file belongs to the retired POC module loader. The v1 planner does not trust or consume that manifest. Its executable identity comes from the assessment declaration and frozen SHA-256.

Run the standalone checks from this directory after staging a synthetic student script:

```sh
../../definition/extern/check-syntax.sh --script "$PWD/student-sum.sh"
../../definition/extern/check-sum.sh --script "$PWD/student-sum.sh"
../../definition/extern/sum-module.sh --script "$PWD/student-sum.sh"
```

The first command reports syntax only. The second preserves the submitted script's output and status; the assessment checks compare stdout to the expected result. The module entrypoint follows the same interface and result contract.

The legacy `configuration.thot.yaml` below belongs to the retired POC runner and does not use this v1 standalone workflow. The table records the original synthetic assessment outcomes. Use `definition/assessment.yaml` for the current interface and command line.

| Student | Syntax | Execution | Expected assessment |
|---|---|---|---|
| student1 | Pass | Prints 42, exit 0 | 10/10 |
| student2 | Pass | Prints 425, exit 0 | 2/10: syntax criterion only |
| student3 | Fail | Skipped because syntax prerequisite failed | 0/10: syntax criterion fails; no functional assertion is made |

These fixtures are synthetic. Guest boot, agent, transport, timeout, or cleanup failures are infrastructure errors; the engine must leave the grade pending rather than apply the rubric to missing evidence.
