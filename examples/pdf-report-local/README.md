# Written report, without virtual machines

Three invented students submit a report in PDF. The tests read it and check that it opens, has two pages and contains a conclusion.

The tests **only read** the submissions: nothing written by a student is executed. For that reason they can use the `local` platform, which runs them directly on your computer. KVM is not needed. Read [when it is safe to use](../../docs/configuration.md#local-platform) before you use it in your own projects.

## Run

1. The administrator allows the platform in `/etc/thot/system.yaml`:

   ```yaml
   schema_version: thot.system/v1
   host: {providers: [kvm-alpine, local]}
   ```

2. Copy this folder and run it:

   ```sh
   thot validate
   thot run
   thot status --watch
   thot report
   ```

Thot shows its warning. If `poppler-utils` is not installed, it also asks before installing it:

```text
Warning: Tests run directly on this computer. Do not use this platform to run
student programs unless Thot is inside a VM.
These packages will be installed on this computer: poppler-utils
Administrator permission is required. Continue? [y/N]
```

## Expected results

| Student | Submission | Grade |
| --- | --- | ---: |
| student-01 | Two pages with a conclusion | 10/10 |
| student-02 | One page with a conclusion | 7/10 |
| student-03 | A text file named `report.pdf` | 0/10 |

The program that reads the PDF is [`definition/extern/read-report`](definition/extern/read-report).
