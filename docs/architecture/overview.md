# Thot Architecture

## 1. Overview

Thot is an automated assessment system that allows professors to define assessment activities, manage student submissions, execute tests against those submissions, evaluate the results and generate student reports and grades.

An assessment activity is represented by a **project**: a self-contained directory containing the reusable assessment definition, one or more configurations for particular groups of students, their deliverables and the results of assessment executions.

The system is built around a central **Thot engine**, which coordinates the different components involved in an assessment process:

- User interaction interfaces, such as the command-line interface (CLI) and the future web interface.
- Test executables, which collect information about student work and can manage the availability of deliverables.
- Sandbox platforms, which provide isolated environments for executing tests.
- Platform agents, which control test execution within sandbox environments.
- Assessment components, which interpret test results and calculate marks and grades.
- Project storage, which maintains configurations, deliverables and information generated throughout an assessment.

Thot separates the process of gathering information from the process of evaluating it. Tests do not determine whether student work is correct or incorrect. They execute predefined operations and return observations. Subsequent assessment components interpret those observations according to the professor's evaluation criteria.

Tests can also manage the lifecycle of deliverables. For example, a test can download a student submission from Google Drive when it is first needed, making it available in the project's delivery directory. Another test can remove a large file once all tests that need it have finished.

This approach supports lazy acquisition and release of deliverables. It avoids downloading every submission before an assessment starts and avoids retaining large files longer than necessary.

The architecture also distinguishes between student-related failures and infrastructure failures. A missing student submission is different from a failed download operation, and neither should automatically be confused with an unsuccessful test result or an assessment mark.

## 2. Architectural principles

The architecture follows these principles.

### 2.1. Project-centred and file-based

A Thot project is a self-contained directory containing the information necessary to define, configure, execute and inspect an assessment activity.

Project files are the authoritative source of information. They use standard formats and directory structures that can be inspected and modified with ordinary tools, such as text editors, image viewers and document readers.

This approach provides:

- **Portability:** projects can be moved between computers and servers.
- **Backup and recovery:** a project, or selected parts of it, can be backed up using standard filesystem tools.
- **Transparency:** professors can inspect configurations, results and evidence without requiring a specialized database interface.
- **Reusability:** assessment definitions can be reused with different student groups and academic years.
- **Flexibility:** professors can modify project files and evaluation rules when necessary.
- **Long-term preservation:** completed assessments can be archived and consulted independently of the current project configuration.

The engine may use temporary databases, indexes or caches internally, but these must not become an alternative authoritative source of project information.

### 2.2. Separation between definition, instance and execution

A project distinguishes between four main elements:

- **Assessment definition:** defines what is being assessed and how the assessment is performed.
- **Assessment instances:** configure the definition for particular groups of students, including their assignments and delivery references.
- **Deliveries:** contain the physical files needed by tests. These files can be acquired on demand and released when no longer needed.
- **Assessment runs:** record individual executions using snapshots of the relevant definition and instance.

This separation allows professors to reuse an assessment definition across different groups, years or delivery collections without duplicating tests and evaluation rules.

### 2.3. Separation of responsibilities

Each component has a well-defined responsibility:

- The engine orchestrates the assessment process.
- User interfaces allow professors to interact with the system.
- Tests execute operations, collect observations and can manage deliverable availability.
- Sandbox platforms provide isolated execution environments.
- Platform providers manage the lifecycle of those environments.
- Platform agents control test execution within their environments.
- Assessment components interpret observations and calculate marks.
- Project storage preserves all relevant information.

There is no separate delivery-agent subsystem. Acquiring, preparing and releasing deliverables are operations performed by tests as part of the assessment workflow.

Components communicate through defined interfaces and data contracts rather than depending on each other's internal implementation.

### 2.4. Execution isolation

Student deliverables and test programs cannot always be trusted. They may execute arbitrary code, modify files, consume excessive resources or require specific system configurations.

Consequently, tests should normally execute inside disposable, isolated environments.

After an assessment finishes, the professor's host environment should remain in its original state, without residual modifications caused by student code or test execution.

Operations that require access to trusted host resources, such as downloading files using professor credentials, must be performed in an appropriately restricted trusted context rather than exposing those credentials to student execution environments.

### 2.5. Extensibility

The architecture must support new:

- User interfaces.
- Test executables and native test modules.
- Deliverable acquisition and management operations implemented as tests.
- Sandbox platforms.
- Assessment rules and aggregation methods.
- Evidence formats and reporting mechanisms.

Adding a new platform or test type should not require modifying the core assessment model.

### 2.6. Reproducibility and traceability

Every assessment execution should preserve sufficient information to understand what happened and, where possible, reproduce the execution.

This includes:

- The assessment definition used.
- The assessment instance used.
- Student submission identities and references.
- The versions or fingerprints of deliverables actually used.
- Test versions.
- Execution parameters.
- Test observations and generated evidence.
- Assessment results.
- Infrastructure and acquisition errors.

A completed run should remain independently inspectable even if the project's current configuration or student roster changes later.

The run records the identity of the deliverables used, but does not necessarily preserve copies of their contents. The professor is responsible for managing deliverable retention and versioning.

## 3. Main components

The architecture is organized around the following components.

```mermaid
flowchart TB
    Professor[Professor]

    subgraph UI["User interaction"]
        CLI[thot CLI]
        WEB[Web GUI]
    end

    ENGINE["Thot Engine"]

    subgraph PROJECT["Project management and storage"]
        DEFINITION[Assessment definition]
        INSTANCES[Assessment instances]
        DELIVERIES[Delivery directory]
        RUNS[Assessment runs]
    end

    subgraph EXECUTION["Test execution"]
        TESTS[Test executables]
        PLATFORMS[Sandbox platforms]
        PROVIDERS[Platform providers]
        AGENTS[Platform agents]
    end

    subgraph ASSESSMENT["Assessment"]
        CHECKS[Checks]
        MARKS[Marks]
        RUBRICS[Rubrics]
        GRADES[Grades]
    end

    Professor --> CLI
    Professor --> WEB
    CLI <--> ENGINE
    WEB <--> ENGINE

    ENGINE <--> PROJECT

    ENGINE --> TESTS
    TESTS <--> DELIVERIES

    ENGINE <--> PLATFORMS
    PLATFORMS <--> PROVIDERS
    PLATFORMS <--> AGENTS
    AGENTS --> TESTS

    ENGINE --> CHECKS
    CHECKS --> MARKS
    MARKS --> RUBRICS
    RUBRICS --> GRADES

    TESTS --> RUNS
    ASSESSMENT --> RUNS
```

### 3.1. Thot engine

The Thot engine is the central component of the system.

It coordinates the other components, supervises their execution and manages the assessment lifecycle.

Its responsibilities include:

- Loading and validating project configurations.
- Managing project information, assessment instances, students and assignments.
- Planning assessment tasks and their dependencies.
- Evaluating test execution requirements and prerequisites.
- Selecting appropriate sandbox platforms for test execution.
- Dispatching tests and monitoring their progress.
- Coordinating deliverable acquisition and release operations performed by tests.
- Collecting test observations and generated artifacts.
- Applying checks, marks, rubrics and grades.
- Managing execution state, errors and recovery.
- Persisting results, evidence and reports.
- Exposing the system functionality through a defined API.

The engine should not implement platform-specific operations or embed the internal logic of individual tests. Instead, it delegates these responsibilities to specialized components through well-defined interfaces.

The engine is implemented primarily in Rust.

It can be used in different deployment modes:

- As a native application, operating directly on a project directory.
- As a background service (`thotd`), exposing an HTTP API to external clients.

The engine's orchestration logic should remain independent of the interface used to access it.

### 3.2. User interaction

Thot provides user interfaces for professors to manage projects and interact with the assessment process.

Two interfaces are envisaged.

#### Command-line interface (CLI)

The CLI (`thot`) is the current user interface.

It allows professors to:

- Create and validate projects.
- Import student information.
- Configure assessment instances, assignments and delivery references.
- Inspect project contents.
- Start and monitor assessments.
- Consult test execution logs and results.
- Generate and inspect reports.

The CLI communicates with the engine through its application interface, either directly or through the HTTP API exposed by `thotd`, depending on the deployment mode.

#### Web GUI

A web-based graphical interface is planned for future development.

It will provide functionality equivalent to the CLI, using the engine API as its backend.

The web interface should remain independent of the engine implementation. Its presentation layer should also be customizable, allowing institutions or professors to adapt its appearance and potentially extend its interface.

A lightweight web server can serve the static interface and forward API requests to the engine.

### 3.3. Deliverables and delivery lifecycle

Deliverables are the physical files submitted by students and required by tests.

All files needed by tests are made available through the project's `deliveries/` directory. This directory is the common storage location for deliverables, regardless of whether they originate from local submissions or an external source.

There is no separate delivery agent responsible for acquiring submissions. Instead, tests can provide the operations needed to obtain, prepare and release deliverables.

For example, a test can:

1. Identify a student's assigned submission using the assessment instance.
2. Check whether the corresponding file is already available in the delivery directory.
3. Download it from Google Drive if necessary.
4. Verify that the acquired file is valid.
5. Make it available to subsequent tests.

Another test, or a cleanup operation associated with the workflow, can remove the file when it is no longer required.

This model supports:

- **Lazy acquisition:** a file is downloaded only when a test needs it.
- **Selective acquisition:** professors can configure which tests trigger the download of each deliverable.
- **Resource management:** large files, such as OVA virtual machine images, can be removed after their final use.
- **Local and external sources:** the same test interface can work with files already present locally or files acquired from Google Drive and other supported sources.
- **Explicit prerequisites:** tests can declare which deliverables must be available before they execute.

The delivery directory must contain the files currently required by the active tests. It does not need to contain every submission permanently.

#### Acquisition tests

An acquisition test is a test whose purpose is to make a deliverable available.

For example, a Google Drive acquisition test can download an OVA file into the appropriate location in `deliveries/`.

Acquisition tests follow the same general test execution contract as other tests. They return observations describing the operation, including whether the file was acquired successfully, whether it was already available, or whether the operation failed.

Acquisition operations must distinguish between:

- A submission that does not exist because the student did not deliver it.
- A submission that exists externally but has not yet been downloaded.
- A submission that is already available locally.
- An acquisition failure caused by an external service, network or permission problem.
- An invalid or corrupted deliverable.

These situations have different meanings and must not be silently treated as equivalent.

#### Release and cleanup tests

A release or cleanup test removes a deliverable from the delivery directory when it is no longer required.

This is particularly important for large deliverables, such as virtual machine images, which can consume significant storage.

The engine must ensure that a file is not released while another active test or run still needs it. Concurrent executions may require shared-file tracking, locks or leases to coordinate access and prevent premature deletion.

Cleanup should also be attempted when execution is interrupted or fails, wherever possible. The engine should record cleanup failures and any files that remain in storage.

#### External source credentials

Tests that acquire files from external sources may need access to professor credentials or API tokens.

Credentials must remain in a trusted host-side context and must not be copied into student execution environments.

An acquisition test can execute in a trusted context with access to a restricted credential service and controlled write access to the delivery directory. The acquired file can subsequently be exposed to sandbox tests through the platform's normal input mechanism.

This keeps external-source authentication separate from untrusted student code execution.

### 3.4. Tests

Tests are executable programs that gather information about student work or perform operations required by an assessment.

A test can be implemented as:

- A shell script.
- A Python program.
- Another interpreted-language script.
- A compiled executable or binary.
- A native Thot test module.

Tests are deliberately independent of the assessment criteria.

Their responsibility is to execute a predefined process and return observations, without deciding whether the student work is correct or incorrect.

A test may:

- Inspect student deliverables.
- Acquire or release deliverables.
- Execute student programs.
- Start or interact with services.
- Collect system information.
- Perform network tests.
- Inspect previous test results.
- Capture screenshots or other evidence.
- Generate documents, diagrams or other artifacts.

Tests can consume either the original student submission or information generated by previous tests.

A test can also provide files that subsequent tests require. This makes deliverable availability part of the test dependency model rather than a separate preliminary phase.

#### Test requirements and prerequisites

Tests can declare requirements that must be satisfied before execution.

Requirements can refer to:

- The existence of a student submission.
- The availability of a particular deliverable in the delivery directory.
- The successful completion of an acquisition or preparation test.
- The successful completion of another test.
- The availability of a particular artifact or observation.
- Other configured execution conditions.

If a requirement is not satisfied, the engine skips the affected test and records the reason.

For example, a test that imports a student's OVA file can require that the corresponding OVA is available in the delivery directory. If the student did not submit an OVA, the test must not attempt the import.

A test that requires a downloaded file can depend on an acquisition test. The acquisition test is executed first, and the consuming test runs only if the file becomes available.

The engine must distinguish between a requirement that is unsatisfied because a student submission is missing and one that is unsatisfied because an infrastructure operation failed.

A skipped test is not necessarily a failed test. Its status and reason must be available to subsequent assessment rules.

#### Test execution contract

A test execution produces a result containing, at minimum:

- Exit code.
- Standard output (`stdout`).
- Standard error (`stderr`).

Depending on the test, it can also produce additional artifacts, such as:

- Screenshots.
- Images.
- Diagrams.
- Documents.
- HTML pages.
- Structured data files.
- Other supporting evidence.

The engine stores these results and artifacts in the student's assessment record.

The exit code is an observation, not an assessment mark. For example, a test returning exit code `1` does not automatically mean that the student has failed an assessment criterion. Its meaning is determined by the corresponding assessment rules.

#### Test modules

Tests can be distributed with Thot or supplied by the professor.

Native test modules are installed with the Thot release and identified through a manifest containing version and integrity information, such as a digest.

This allows the engine to manage test availability, compatibility and reproducibility.

Instructor-provided programs can be stored within the assessment definition and executed using the same general test execution contract.

### 3.5. Sandbox platforms

Sandbox platforms provide isolated environments where tests are executed.

They are responsible for providing an appropriate execution environment and managing its lifecycle.

A platform can be based on:

- A virtual machine.
- A container.
- A local execution environment.

Each sandbox environment contains a **Thot platform agent**, which runs inside that environment and communicates remotely with the Thot engine.

The platform agent is a privileged process within its execution environment. It receives execution requests from the engine, controls test execution, collects results and reports progress.

The agent is not responsible for managing the external lifecycle of the virtualization or container infrastructure. That responsibility belongs to the corresponding host-side platform provider or runtime.

This distinction separates two operations:

1. **Environment management:** creating, starting, stopping and destroying execution environments.
2. **Test execution management:** receiving test requests, executing programs inside an environment and returning results.

#### Platform agent

The platform agent is the execution endpoint inside a sandbox.

Its responsibilities include:

- Establishing communication with the Thot engine.
- Registering or identifying its execution environment.
- Receiving execution requests.
- Receiving test modules and supporting files.
- Providing controlled, preferably read-only, access to student deliverables.
- Executing tests.
- Capturing exit codes, stdout and stderr.
- Collecting generated artifacts.
- Reporting execution progress.
- Returning results to the engine.
- Managing temporary files and execution processes.
- Reporting execution errors.

The agent must distinguish between its own privileged operations and the execution of potentially untrusted test programs.

Tests should run with the minimum privileges necessary. Student code must not automatically inherit the privileges of the platform agent.

The communication channel between the engine and the agent must be authenticated and restricted to the operations required for test execution.

The agent does not need general access to external delivery credentials. Acquisition operations that require such credentials are handled in a trusted context outside the student sandbox.

#### Platform providers

A platform provider manages the infrastructure required to create and control sandbox environments.

For example, a KVM provider interacts with libvirt and QEMU/KVM to create and destroy virtual machines.

A Docker provider interacts with the Docker runtime to create and remove containers.

The provider is conceptually separate from the platform agent, even if both are implemented within the same software package.

The engine can use providers to prepare an environment and then communicate with the agent running inside it.

#### Current and planned platforms

| Platform | Description | Status |
|---|---|---|
| `kvm-alpine` | Disposable KVM virtual machines based on an Alpine Linux baseline, with a Thot agent inside the guest. | Implemented |
| `kvm-debian` | Disposable KVM virtual machines based on a Debian Linux baseline, with a Thot agent inside the guest. | Implemented |
| `local` | Executes tests directly on the host environment. | Planned |
| `docker-container` | Executes tests inside disposable Docker containers, with an agent inside the container. | Planned |

The local platform is useful for tests that do not execute potentially harmful student code, such as PDF inspection or other document analysis.

It can also be useful when Thot itself is already running inside an appropriately isolated virtual machine.

Docker provides a lighter alternative to full virtual machines for tests that do not require a separate kernel or a complete operating system.

The choice of platform depends on the requirements and security characteristics of each test.

#### KVM platforms

The KVM platforms use disposable virtual machines created from prepared operating system baselines.

The general execution model is:

1. Prepare or validate the platform baseline.
2. Create a disposable clone for a student.
3. Configure the guest and its communication channel.
4. Start the guest.
5. Start or activate the Thot platform agent inside the guest.
6. Establish communication between the agent and the engine.
7. Transfer test modules and configure access to required student inputs.
8. Execute the requested tests.
9. Collect observations and generated artifacts.
10. Stop and remove the disposable environment.

The `kvm-alpine` implementation uses an Alpine Linux guest and a dedicated agent.

Native modules are transferred to the guest and executed there.

The default input and control transport uses VSOCK. An optional virtiofs mode exports a read-only input share and a separate writable output directory.

In virtiofs mode, the writable output share uses the host filesystem directly. It does not currently enforce a disk quota while a test is running.

The `kvm-debian` platform follows the same general architectural contract but uses a Debian guest environment.

#### Platform independence

The engine must not depend on the internal implementation of a specific sandbox platform.

For example, it should not need to know whether a test is executed through QEMU/KVM, Docker or directly on the host.

It should only need to know:

- Which platform is available.
- Which capabilities it provides.
- Which execution requirements it supports.
- How to prepare or request an execution environment.
- How to communicate with its platform agent.
- How to receive progress and results.

This separation makes it possible to introduce additional execution platforms without changing the assessment model.

### 3.6. Assessment components

Assessment components interpret test observations and calculate evaluation results.

They are logically independent of test execution.

The assessment process is organized into four levels: checks, marks, rubrics and grades.

#### Checks

A check evaluates a condition over one or more test results.

It returns a Boolean result, represented as:

- `1`: condition satisfied (pass).
- `0`: condition not satisfied (fail).

Checks can operate on different parts of a test result, including:

- Exit code.
- Standard output.
- Standard error.
- Structured output.
- Other generated information.

Different check types provide different evaluation mechanisms, for example:

- Direct value comparison.
- String comparison.
- Regular expression matching.
- JSONPath expressions.
- Other structured-data conditions.

A check does not execute a test. It only interprets information already collected.

Checks can also be configured with applicability conditions. For example, a check that evaluates the contents of a required document should not be evaluated when the student has not submitted that document.

This distinction is important: an inapplicable criterion is not necessarily a failed criterion. The professor defines how such cases affect the corresponding mark or grade.

#### Marks

A mark evaluates a condition or applies a formula to test results and returns a numerical value between `0` and `1`.

Unlike a check, which provides a binary result, a mark allows partial evaluation.

Examples include:

- Assigning a full mark when a specific value is obtained.
- Assigning partial marks according to the number of detected elements.
- Calculating a proportion from a numerical test result.
- Applying a formula to several observations.

Marks provide the numerical results used by rubrics.

A mark may also have an applicability condition. If the required submission is missing, the mark can be marked as not applicable rather than automatically assigning zero. The professor's configuration determines how this affects aggregation.

#### Rubrics

A rubric represents the evaluation of a particular concept or criterion.

It aggregates one or more checks and marks according to a configured aggregation method.

For example, a rubric evaluating a web server could combine:

- A check verifying that the service is accessible.
- A mark measuring its response time.
- A check verifying the expected HTML content.

The aggregation formula determines the resulting rubric mark.

Rubrics allow professors to define meaningful evaluation criteria independently of the technical implementation of the tests.

#### Grades

Grades aggregate rubric results into higher-level evaluation results.

A project can define:

- A single final grade evaluating the complete student activity.
- Several independent grades evaluating different subjects or learning outcomes.

For example, in the Spanish vocational education system, different grades may correspond to *Resultados de Aprendizaje* (RA).

Each grade is calculated by aggregating the relevant rubrics according to its configured formula and weighting.

#### Assessment hierarchy

The complete evaluation process can be represented as follows:

```mermaid
flowchart TD
    T1[Test 1 observations]
    T2[Test 2 observations]
    T3[Test 3 observations]

    C1[Check 1: pass / fail]
    C2[Check 2: pass / fail]

    M1[Mark 1: 0..1]
    M2[Mark 2: 0..1]

    R1[Rubric: Concept A]
    R2[Rubric: Concept B]
    R3[Rubric: Concept C]

    G1[Grade: Learning Outcome 1]
    G2[Grade: Learning Outcome 2]

    FINAL[Final project grade]

    T1 --> C1
    T1 --> M1
    T2 --> C2
    T2 --> M2
    T3 --> M2

    C1 --> R1
    M1 --> R1
    C2 --> R2
    M2 --> R2

    R1 --> G1
    R2 --> G1
    R2 --> G2
    R3 --> G2

    G1 --> FINAL
    G2 --> FINAL
```

The relationships between tests, checks, marks, rubrics and grades are defined by the project configuration.

Not every test needs to be associated with an evaluation criterion. Some tests can provide supporting information or evidence without directly contributing to a mark.

Likewise, a test can be used by multiple checks or marks, allowing the same observation to support different evaluation criteria.

Execution requirements and assessment checks have different purposes:

- **Execution requirements** determine whether a test can run.
- **Assessment checks** interpret observations and determine whether an evaluation condition is satisfied.

They must not be conflated.

## 4. Project data model

Thot is project-centred and file-based.

A project represents one assessment activity and contains the reusable assessment definition, its assessment instances, the corresponding student deliveries and the assessment runs.

The data model distinguishes four main elements:

1. Assessment definition.
2. Assessment instances.
3. Deliveries.
4. Assessment runs.

This distinction is fundamental to project reuse, backup, portability and historical preservation.

### 4.1. Assessment definition

The assessment definition describes the assessment activity independently of the students participating in it.

It describes what must be evaluated and how the evaluation is performed.

It includes:

- Project identification and metadata.
- Sandbox platform requirements and configuration.
- Test definitions and execution parameters.
- Test dependencies and execution requirements.
- Deliverable acquisition and release test definitions.
- Instructor-provided external test programs.
- Native test module references.
- Checks.
- Marks.
- Rubrics.
- Grades.
- Resource limits and other general execution settings.

Assessment definition is intended to be reusable.

For example, a professor can define an activity once and reuse it:

- With different class groups in the same academic year.
- In successive academic years.
- With different student rosters.
- With different sets of student submissions.

Reusing an assessment should not require duplicating its tests, scripts or evaluation rules.

The professor only needs to create or customize an assessment instance for each group.

Assessment definition can evolve independently of existing assessment runs. Completed runs preserve the configuration snapshot used during their execution.

### 4.2. Assessment instances

An assessment instance customizes an assessment definition for a particular group of students.

It identifies the participants and establishes the relationship between students, assignments and deliveries.

It includes:

- Student roster.
- Student identification information.
- Assignment definitions.
- Associations between students and assignments.
- References identifying the expected deliverables for each student and assignment.
- External delivery source references or other relevant mapping information.

The instance describes which deliverables are expected and where they can be obtained. It does not require that all those files are already downloaded into the delivery directory.

For example, the assessment definition can be reused with two different groups:

```mermaid
flowchart TB
    DEFINITION["Assessment definition<br/>Tests, checks, marks, rubrics and grades"]

    subgraph GROUP1["Assessment instance - Group A"]
        A1[Student A1]
        A2[Student A2]
        A3[Student A3]
    end

    subgraph GROUP2["Assessment instance - Group B"]
        B1[Student B1]
        B2[Student B2]
        B3[Student B3]
    end

    DEFINITION --> GROUP1
    DEFINITION --> GROUP2
```

Each group has its own student roster and delivery references, but both reuse the same assessment definition.

Changing the student list or delivery mappings does not require modifying the assessment definition.

The assessment instance is the source used when creating a new assessment run.

A project can contain multiple instances, allowing the same assessment definition to be applied to different groups or academic years.

### 4.3. Deliveries

Deliveries contain the physical files required by tests.

They are stored separately from the assessment definition, instances and assessment runs.

For activities involving physical deliverables, such as ZIP files, scripts, documents, virtual machine images or other files, a dedicated delivery directory contains the files currently available to the assessment workflow.

A delivery can originate from:

- A local directory.
- Google Drive.
- Another supported external source.
- A file already present in the project.

The assessment instance associates students and assignments with logical delivery references. Tests use those references to determine which files are required and where to obtain them.

A delivery does not necessarily need to be downloaded before an assessment starts. It can be acquired by a test when it is first needed.

Similarly, a delivery does not need to remain in the directory after its last dependent test has finished.

This provides several advantages:

- The same submission can be evaluated multiple times.
- Different assessment instances can reference the same deliverable.
- Professors can replace or update submissions without modifying the assessment definition.
- Large files can be downloaded only when required.
- Large files can be removed when no longer needed.
- Deliveries can be backed up independently.
- Large deliverable files do not need to be duplicated in every assessment run.

#### Delivery identity and versioning

The engine must be able to identify which deliverable was used by a particular test.

A delivery reference should provide enough information to identify the file, including, where available:

- Student and assignment identity.
- Logical delivery identifier.
- Original source and source identifier.
- File name and location.
- File size.
- Content digest or another fingerprint.
- Relevant source version or modification information.

The exact metadata depends on the delivery source and the professor's versioning practices.

The professor remains responsible for preserving the original deliverables and managing their versions. The engine records which version it used but does not necessarily retain a permanent copy of the file.

#### Delivery availability

The delivery directory represents the current availability of files, not necessarily the complete set of submissions.

A file can be:

- Expected but not yet downloaded.
- Available in the delivery directory.
- Missing because the student did not submit it.
- Unavailable because acquisition failed.
- Removed after its last use.

The engine and tests must preserve these distinctions in execution records.

The engine must also coordinate access when multiple tests or runs use the same file. A file must not be removed while it is still required by another active operation.

### 4.4. Assessment runs

An assessment run represents one execution of an assessment instance.

Every time the professor executes `thot run`, the engine creates a new run structure.

A run contains:

- A snapshot of the assessment definition used.
- A copy of the assessment instance used.
- References and identity information for the deliveries used.
- Student expedients.
- Test execution results.
- Test logs and observations.
- Generated evidence and artifacts.
- Assessment results.
- Rubric marks.
- Student grades.
- Reports.
- Execution logs and diagnostic information.

The assessment instance is copied into the run so that changes to the current roster, assignments or delivery mappings do not affect historical results.

The assessment definition should also be versioned or snapshotted sufficiently to reconstruct the exact assessment definition used.

A run does not copy the deliverables themselves. Deliverables can be very large and are managed separately in the project delivery directory.

Instead, the run records references and identifying metadata for the exact deliverables used by its tests.

The professor is responsible for preserving the corresponding source files and managing their versioning. If a deliverable is later removed, the run remains inspectable, but reproducing the test may no longer be possible unless the original file is available again.

A completed run should remain independently inspectable, even if the current project configuration has changed significantly.

#### Student expedients

Each student has an assessment record, or *expedient*, inside the run.

It contains all information relevant to that student's evaluation:

- Student identification.
- Assignment information.
- Expected deliverables and their availability status.
- References and identity information for acquired submissions.
- Test execution history.
- Observations.
- Evidence.
- Checks and marks.
- Rubric results.
- Grades.
- Skipped tests and their reasons.
- Acquisition and cleanup operations.
- Errors and diagnostic information.

The student expedient should remain independently inspectable and useful for reviewing or justifying an assessment decision.

### 4.5. Conceptual directory structure

A possible project structure is:

```text
project/
│
├── project.yaml
│
├── definition/
│   ├── definition.thot.yaml
│   └── extern/
│       ├── test_vm.py
│       ├── test_web.py
│       ├── acquire_drive.py
│       ├── release_delivery.py
│       └── ...
│
├── instances/
│   ├── group-a/
│   │   ├── instance.yaml
│   │   ├── students.csv
│   │   └── assignments.yaml
│   │
│   └── group-b/
│       ├── instance.yaml
│       ├── students.csv
│       └── assignments.yaml
│
├── deliveries/
│   ├── assignment-01/
│   │   ├── student-001.zip
│   │   └── ...
│   │
│   └── assignment-02/
│       ├── student-001.ova
│       └── ...
│
└── runs/
    ├── run-001/
    │   ├── run.yaml
    │   │
    │   ├── definition/
    │   │   └── ...
    │   │
    │   ├── instance/
    │   │   ├── instance.yaml
    │   │   ├── students.csv
    │   │   └── assignments.yaml
    │   │
    │   ├── students/
    │   │   ├── student-001.yaml
    │   │   ├── student-002.yaml
    │   │   │
    │   │   ├── student-001/
    │   │   │   ├── tests/
    │   │   │   ├── assessment/
    │   │   │   ├── evidence/
    │   │   │   └── report/
    │   │   │
    │   │   └── student-002/
    │   │       └── ...
    │   │
    │   ├── logs/
    │   ├── reports/
    │   └── grades/
    │
    └── run-002/
        └── ...
```

This structure is conceptual. The actual implementation can evolve its directory layout while preserving the separation of responsibilities.

In particular:

- `definition/` contains the reusable assessment definition, including tests and assessment rules.
- `instances/` contains group-specific configurations.
- `deliveries/` contains the physical files currently available to tests.
- `runs/` contains independent historical executions, including snapshots and results.

The delivery directory can be populated progressively during execution and cleaned up when files are no longer needed.

The exact division of configuration files between `project.yaml`, `definition/` and each instance directory can evolve without changing the conceptual model.

### 4.6. Reuse, backup and portability

The separation of project data allows professors to operate on different parts of an assessment independently.

For example:

| Required operation | Relevant project information |
|---|---|
| Reuse an assessment in another academic year | Assessment definition |
| Apply the same assessment to another class | Assessment definition plus a new instance |
| Change the participating students | Assessment instance |
| Change expected submissions or their sources | Assessment instance |
| Acquire submissions when needed | Tests and delivery references |
| Review a previous assessment | Corresponding run |
| Archive a completed assessment | Run, snapshots, evidence and preserved delivery inputs where required |
| Backup the complete activity | Entire project directory |
| Reuse tests and evaluation criteria | Assessment definition |

A project can therefore be maintained as a reusable assessment definition, with multiple group-specific instances and independent assessment runs.

Care must be taken when archiving only part of a project: a run must retain or reference all required configuration snapshots, delivery identities and evidence to remain independently meaningful. Since the run does not copy deliverables, preserving the original files is necessary if the professor expects to reproduce the execution later.

## 5. Assessment execution workflow

The engine coordinates the complete assessment lifecycle.

An assessment consists of several phases:

1. Project and instance validation.
2. Assessment initialization.
3. Configuration snapshot.
4. Test planning and requirement evaluation.
5. Deliverable acquisition when required.
6. Test execution.
7. Deliverable release when no longer required.
8. Result collection.
9. Assessment calculation.
10. Evidence and report generation.

These phases are logically distinct but need not be executed as completely separate stages. Deliverable acquisition and release are integrated into the test dependency workflow.

### 5.1. Project validation

Before starting an assessment, the engine validates the project configuration.

Validation includes:

- Project structure and required files.
- Assessment definition.
- Assessment instance, student roster and assignment mapping.
- Delivery references and source configuration.
- Test definitions, dependencies and requirements.
- Availability and compatibility of test modules.
- Assessment rules and aggregation formulas.
- Sandbox platform availability and capabilities.

Validation should detect configuration errors before execution whenever possible.

It should not require that every external deliverable has already been downloaded. The availability of a file can be determined at execution time by the appropriate acquisition test.

### 5.2. Assessment initialization

The engine creates a new assessment run.

The run receives a unique identifier and records the relevant configuration versions.

The engine creates:

- A snapshot of the assessment definition.
- A copy of the selected assessment instance, including its student roster and delivery references.
- The initial student expedients.
- The initial execution state.

The run records the identity of the project, definition and instance from which it was created.

### 5.3. Test planning and requirement evaluation

The engine determines which tests must be executed and in which order.

Test definitions may specify dependencies on other tests and requirements concerning deliverable availability.

For example, a workflow involving a student-submitted virtual machine could be:

1. Check whether the student has an assigned OVA submission.
2. Acquire the OVA from Google Drive if it is not already available locally.
3. Verify that the file is available and valid.
4. Import the OVA into a disposable virtual machine environment.
5. Start the virtual machine.
6. Inspect its services.
7. Stop and remove the virtual machine.
8. Release the OVA file when no other test needs it.

If the student did not submit an OVA, the acquisition and subsequent tests that require it should be skipped with an appropriate reason.

The engine must not attempt to import a missing file or interpret its absence as an infrastructure failure.

If the submission exists but the download fails because of a network or authentication problem, the engine records an acquisition or infrastructure error instead.

### 5.4. Deliverable acquisition

When a test requires a deliverable that is not available in the delivery directory, the corresponding acquisition test is executed.

The acquisition test obtains the file from its configured source and makes it available in the project's delivery directory.

The operation can include:

- Resolving the student's delivery reference.
- Checking whether the file is already available.
- Downloading or copying the file.
- Validating its integrity.
- Recording its identity and metadata.
- Making it available to dependent tests.

Acquisition tests can be configured to run only when a file is needed, allowing professors to control when large submissions are downloaded.

Credentials and external source access must remain in a trusted execution context. The acquired file is subsequently provided to sandbox tests through the platform's controlled input mechanism.

### 5.5. Test execution

Once its requirements are satisfied, a test can execute.

Tests are executed sequentially for each student when their dependencies require it.

Different students can be processed concurrently, subject to configurable resource and parallelism limits.

The engine selects an appropriate sandbox platform and requests an execution environment from its provider.

Once the environment is available, the platform agent inside the sandbox establishes communication with the engine.

The engine sends execution requests and the required test modules and inputs to the agent.

The agent executes the tests and returns their observations and artifacts.

The engine records the identity of the deliverables used by each test.

### 5.6. Deliverable release and cleanup

When a deliverable is no longer needed, a release or cleanup test can remove it from the delivery directory.

The engine must know whether other active tests or runs still depend on the same file before allowing it to be removed.

This is particularly important when:

- Multiple tests for one student use the same file.
- Multiple students or runs share a deliverable.
- Different assessment instances reference the same physical file.
- Tests execute concurrently.

The engine should coordinate file access and release using a suitable locking, reference-counting or lease mechanism.

Cleanup should also be attempted when a run is interrupted or fails. Any files that cannot be removed must be recorded so that the professor can inspect or clean them later.

### 5.7. Assessment calculation

Once the required test observations are available, the engine evaluates the configured assessment rules.

It executes checks and marks, aggregates their results into rubrics and calculates the corresponding grades.

The assessment process must distinguish between:

- Successful test execution with observations indicating an unsuccessful student result.
- Test execution errors.
- Tests skipped because their requirements were not satisfied.
- Missing student submissions.
- Infrastructure or acquisition failures that prevent reliable execution.
- Assessment criteria that are not applicable because a required submission is missing.

The professor can configure how missing submissions affect the assessment. For example, a rubric can be made inapplicable when a required document has not been submitted, rather than evaluating its contents or automatically assigning a zero.

Infrastructure failures must not be interpreted as student failures or converted into marks.

### 5.8. Evidence and report generation

The engine stores the observations, evidence and assessment results.

It can then generate reports containing:

- Student identification.
- Assessment status.
- Expected deliverables and their availability.
- Test execution results.
- Skipped tests and their reasons.
- Checks and marks.
- Rubric results.
- Final grades.
- Supporting evidence.
- Acquisition and cleanup information.
- Execution errors and relevant diagnostic information.

### 5.9. Execution sequence

The following diagram illustrates the general workflow.

```mermaid
sequenceDiagram
    actor Professor
    participant UI as CLI / Web GUI
    participant Engine as Thot Engine
    participant Project as Project Storage
    participant Test as Test Executor
    participant Source as External Source
    participant Provider as Platform Provider
    participant Agent as Sandbox Platform Agent
    participant Guest as Sandbox Environment
    participant Assessment as Assessment Engine

    Professor->>UI: Start assessment
    UI->>Engine: thot run
    Engine->>Project: Read definition and selected instance
    Engine->>Project: Create run and snapshot configuration
    Project-->>Engine: Run ID
    Engine-->>UI: Run ID

    Engine->>Engine: Validate and plan execution

    loop Each student
        Engine->>Engine: Evaluate test requirements

        alt Required submission exists but is not local
            Engine->>Test: Execute acquisition test
            Test->>Source: Download submission
            Source-->>Test: Deliverable
            Test->>Project: Store file in deliveries/
            Test-->>Engine: Acquisition result and file identity
            Engine->>Project: Record acquisition metadata
        else Required submission is missing
            Engine->>Engine: Skip dependent tests
        end

        opt Requirements satisfied
            Engine->>Provider: Prepare disposable environment
            Provider->>Guest: Create and start environment
            Guest->>Agent: Start platform agent
            Agent-->>Engine: Establish remote connection

            loop Each required test
                Engine->>Agent: Execute test request
                Agent->>Guest: Prepare inputs and execute test
                Guest-->>Agent: Exit code, stdout, stderr and artifacts
                Agent-->>Engine: Observations and progress
                Engine->>Project: Persist test results and evidence
            end

            Engine->>Provider: Destroy disposable environment
            Provider->>Guest: Stop and remove environment
        end

        opt Deliverable no longer needed
            Engine->>Test: Execute release test
            Test->>Project: Remove deliverable from deliveries/
            Test-->>Engine: Cleanup result
            Engine->>Project: Record cleanup result
        end

        Engine->>Assessment: Evaluate available observations and applicability
        Assessment-->>Engine: Checks, marks, rubrics and grades
        Engine->>Project: Persist student expedient
    end

    Engine->>Project: Generate reports and finalize run
    Engine-->>UI: Assessment completed
    UI-->>Professor: Display results
```

## 6. Execution management and reliability

### 6.1. Test dependencies and requirements

Tests can depend on previous tests.

For example:

```mermaid
flowchart TD
    A[Check expected submission]
    B[Acquire student OVA]
    C[Import OVA]
    D[Start VM]
    E[Inspect web service]
    F[Capture screenshot]
    G[Stop and remove VM]
    H[Release OVA]
    I[Evaluate observations]

    A --> B
    B --> C
    C --> D
    D --> E
    D --> F
    E --> G
    F --> G
    G --> H
    E --> I
    F --> I
```

The engine must respect these dependencies when planning execution.

A test whose prerequisites have not been successfully completed should not execute unless its configuration explicitly allows it.

Requirements can include the availability of a particular deliverable. This prevents tests from being executed when the student has not submitted the required file.

The engine must distinguish between:

- A requirement that is not satisfied because the student did not submit a file.
- A requirement that is not satisfied because an acquisition test has not yet run.
- A requirement that remains unsatisfied because acquisition failed.
- A requirement that is satisfied because the deliverable is available.

A skipped test must record the reason for its status.

### 6.2. Deliverable lifecycle and concurrency

Deliverables can be shared by multiple tests and potentially by multiple concurrent runs.

The engine must coordinate their lifecycle to avoid race conditions.

For example, if two tests require the same OVA, one test must not remove it while the other is still using it.

Possible mechanisms include:

- File locks.
- Reference counts for active consumers.
- Explicit acquisition and release dependencies.
- Leases associated with active test executions.

The exact mechanism can evolve, but the engine must enforce the underlying rule: a deliverable can only be released when no active operation requires it.

The engine should also handle stale files left behind by interrupted runs. It should be possible to identify files that are no longer referenced by active executions and clean them safely.

### 6.3. Parallelism

The engine supports concurrent assessment of different students, subject to configurable limits.

Within an individual student assessment, tests normally execute sequentially according to their dependencies.

This allows Thot to balance execution time against the available CPU, memory, storage and virtualization resources.

Parallelism should be managed centrally by the engine rather than independently by each platform agent.

The same coordination applies to shared deliverables: concurrent tests and runs must not interfere with each other's file acquisition or cleanup.

### 6.4. Execution states

The engine maintains explicit execution states for runs, students and tests.

Typical states include:

- Pending.
- Running.
- Completed.
- Failed.
- Skipped.
- Interrupted.
- Infrastructure error.

Additional states or result classifications may be useful for delivery management, including:

- Expected but not acquired.
- Available.
- Missing submission.
- Acquisition failed.
- Released.
- Cleanup failed.

The distinction between test outcomes and infrastructure errors is particularly important.

For example, a student test returning a non-zero exit code is a completed test execution. A sandbox that cannot start is an infrastructure error.

Likewise, a missing student submission is not equivalent to a failed download operation.

These situations must be reported separately and must not automatically affect the student's mark.

### 6.5. Recovery and persistence

The engine must preserve enough execution information to recover from interruptions.

The run storage should record progress incrementally, including:

- Completed tests.
- Observations and generated artifacts.
- Acquired deliverable identities.
- Deliverable availability and release operations.
- Active or incomplete execution tasks.
- Assessment results.

Where possible, recovery should resume from the last consistent execution state rather than restarting the entire assessment.

The engine must also reconcile the recorded deliverable state with the actual contents of the delivery directory after an interruption. A file recorded as available may have been removed or become inaccessible while the engine was stopped.

Updates to important structured files should be performed atomically to avoid partially written results.

Execution logs should provide sufficient information to diagnose failures and understand the sequence of operations.

### 6.6. Run immutability and historical integrity

A run represents a historical assessment execution.

Its configuration snapshots, student mappings, test observations and grades should not change when the current project configuration is modified.

If a professor wants to perform a new assessment after modifying tests, students or evaluation rules, the engine creates another run.

Corrections to an existing run, where permitted, should be explicitly recorded rather than silently replacing historical information.

The run must preserve the identity of every deliverable used, including relevant source information and content fingerprints where available.

The physical deliverables themselves remain outside the run. Their long-term preservation is the professor's responsibility.

This ensures that assessment decisions can be traced back to the configuration and inputs that produced them, even though reproducing an execution may require the original deliverables to be preserved separately.

## 7. Security and isolation

Thot executes programs that may contain student-controlled code. Security is therefore a fundamental architectural concern.

The architecture distinguishes between:

- The trusted professor host.
- The Thot engine.
- Host-side infrastructure providers.
- Trusted test operations that require access to host resources.
- The sandbox environment.
- The privileged platform agent inside the sandbox.
- Potentially untrusted test executables and student code.

```mermaid
flowchart TB
    subgraph HOST["Professor host - trusted environment"]
        ENGINE[Thot Engine]
        STORE[Project storage]
        CREDS[External source credentials]
        PROVIDER[Host-side platform provider]
        ACQUIRE["Trusted acquisition tests"]
    end

    subgraph SANDBOX["Disposable sandbox - isolated environment"]
        AGENT["Thot platform agent<br/>Privileged inside sandbox"]
        INPUT[Student submission]
        TEST["Test executables<br/>Untrusted / restricted"]
        OUTPUT[Generated artifacts]

        AGENT --> TEST
        INPUT --> TEST
        TEST --> OUTPUT
    end

    ENGINE <--> STORE
    ENGINE <--> PROVIDER
    ENGINE <--> ACQUIRE

    ACQUIRE --> CREDS
    ACQUIRE --> STORE

    PROVIDER --> SANDBOX
    AGENT <-->|Authenticated remote channel| ENGINE
    STORE -->|Controlled input transfer| AGENT
    OUTPUT --> AGENT
    AGENT -->|Results and artifacts| ENGINE
```

The following security principles apply:

- Student programs should not execute directly on the professor's host by default.
- Sandbox environments should be disposable.
- The platform agent should run inside the sandbox and communicate remotely with the engine.
- Agent privileges should be limited to the sandbox environment.
- Test executables should run with the minimum privileges necessary.
- The agent should expose only the operations required by the engine.
- External delivery credentials must remain in a trusted host-side context.
- Student environments must not have access to delivery credentials.
- Host filesystem access must be explicitly restricted.
- Input files should preferably be exposed read-only.
- Generated output should be collected through controlled mechanisms.
- Resource consumption should be limited wherever the platform supports it.
- Infrastructure operations should be separated from arbitrary test execution.
- The agent must not interpret student-controlled output as privileged commands.
- Agent communication must be authenticated and restricted.

Acquisition tests that access external services must not expose credentials to untrusted test code. They should run in a trusted context with restricted permissions and controlled access to the delivery directory.

The platform agent is a privileged component and therefore represents an important security boundary. Its communication protocol and exposed operations should be carefully restricted.

The `local` platform is an explicit exception to the normal isolation model. Its use should be limited to tests considered safe for host execution or to environments where the host is already appropriately isolated.

## 8. Infrastructure and virtualization integration

Some assessment activities require managing external infrastructure rather than simply executing a test executable.

A relevant example is the evaluation of student-submitted virtual machines.

In this scenario, Thot needs to import, start, inspect and remove virtual machines using a virtualization provider.

The engine delegates these operations to the corresponding infrastructure integration.

For VirtualBox, the current daemon architecture uses a separate VirtualBox agent that interacts with the VirtualBox host.

This infrastructure integration is distinct from the sandbox platform agents used for test execution.

The following diagram illustrates the distinction:

```mermaid
flowchart TB
    CLI[thot CLI]
    API[thotd HTTP API]
    ENGINE[Thot Engine]

    VBOX[VirtualBox infrastructure agent]
    HOST[VirtualBox host]

    KVM[Libvirt / KVM provider]
    GUEST[Disposable KVM guest]
    AGENT[Thot platform agent]
    TESTS[Test executables]

    STORE[Project run store]

    CLI --> API
    API --> ENGINE

    ENGINE --> VBOX
    VBOX --> HOST

    ENGINE --> KVM
    KVM --> GUEST
    GUEST --> AGENT
    AGENT <--> ENGINE
    AGENT --> TESTS

    ENGINE --> STORE
```

The VirtualBox agent manages external VM infrastructure, whereas the KVM platform agent runs inside the guest and controls test execution.

These responsibilities should remain conceptually separate.

For example, the current OVA screening workflow checks whether a submitted virtual machine can be imported, started, stopped and removed.

A successful VM start does not establish that its operating system booted successfully. Further tests must independently verify the services and behavior required by the assessment.

In the long term, infrastructure providers should expose explicit, well-defined capabilities so that the engine can distinguish infrastructure management from test execution.

# 9. Deployment architecture

## 9.1. Service-based architecture

Thot always operates as a background service. The engine runs inside the `thotd` process and exposes an HTTP API through which all other components interact with it.

The engine is responsible for coordinating assessment workflows, managing project state, scheduling test execution, communicating with execution environments, evaluating results and persisting assessment data.

The command-line interface (`thot`) and the Web GUI are clients of this service. They do not execute assessment logic themselves: they submit requests to the engine and retrieve results through the API. This separation allows different interfaces to coexist without duplicating core functionality.

The service can run on a professor's workstation, a dedicated assessment server or another suitable Linux host. The deployment location does not change the logical architecture.

```mermaid
flowchart TB
    PROFESSOR[Professor]

    subgraph CLIENTS["Client applications"]
        CLI["thot CLI"]
        WEB["Web GUI"]
        OTHER["Other API clients"]
    end

    subgraph HOST["Thot host"]
        subgraph SERVICE["thotd service"]
            API["HTTP API"]
            ENGINE["Thot engine"]
            STORAGE["Project storage"]
            PROVIDERS["Platform providers"]
            TRUSTED["Trusted test executors"]
        end

        VBOX["VirtualBox infrastructure agent"]
    end

    subgraph SANDBOXES["Disposable execution environments"]
        AGENT["Thot platform agent"]
        TESTS["Test executables"]
    end

    PROFESSOR --> CLI
    PROFESSOR --> WEB
    PROFESSOR --> OTHER

    CLI <--> API
    WEB <--> API
    OTHER <--> API

    API <--> ENGINE
    ENGINE <--> STORAGE
    ENGINE <--> PROVIDERS
    ENGINE <--> TRUSTED

    PROVIDERS <--> VBOX
    PROVIDERS --> SANDBOXES
    ENGINE <-->|Remote communication| AGENT
    AGENT --> TESTS
```

The diagram represents logical responsibilities, not necessarily separate operating-system processes. The HTTP API, engine, project storage interface, platform providers and trusted test executors can initially be implemented as modules within `thotd`. Their interfaces should nevertheless remain clearly defined so that individual components can be separated into independent processes in the future if required.

## 9.2. Client applications

Client applications interact with `thotd` exclusively through its HTTP API.

The main clients are:

- **Thot CLI (`thot`):** Provides command-line access to project management, student and delivery management, assessment configuration, execution and reporting operations.
- **Web GUI:** Provides a graphical interface for professors to manage projects, configure assessments, monitor execution and inspect results.
- **Other clients:** The API allows future integrations with external applications, learning management systems or automated workflows.

Clients are responsible for presenting information and collecting user input. Assessment orchestration, execution and evaluation remain responsibilities of the engine.

## 9.3. Thot host environment

The Thot host is the machine where the `thotd` service runs. It provides the trusted environment required to manage projects and coordinate assessment execution.

Its responsibilities include:

- Running the Thot engine and exposing its HTTP API.
- Accessing project configuration, student information, deliveries and assessment results.
- Managing execution schedules and resource limits.
- Communicating with platform providers and execution agents.
- Running trusted operations that require access to host resources or external credentials.
- Persisting execution state, logs, evidence and reports.

The host must be considered a trusted environment. In particular, credentials for external services, such as Google Drive, must remain outside disposable execution environments and must never be exposed to student code.

### Platform providers

Platform providers implement the host-side operations required to manage execution environments.

Examples include:

- `kvm-alpine`: Creates and manages disposable Alpine Linux virtual machines using KVM/libvirt.
- `kvm-debian`: Creates and manages disposable Debian virtual machines using KVM/libvirt.
- `docker-container` (planned): Creates and manages disposable Docker containers.
- `local` (planned): Executes tests directly on the host when the operation is considered safe or when Thot itself runs inside an appropriately isolated environment.

A provider is responsible for infrastructure lifecycle operations such as creating, starting, stopping and destroying execution environments. It does not evaluate student work or determine assessment results.

### Trusted test executors

Some operations require access to resources that must not be exposed to student code or sandbox environments. Examples include downloading deliveries from Google Drive, accessing external services using instructor credentials, or performing controlled operations on the host.

These operations are executed in a trusted host-side context, under the control of the engine. Access to credentials and host resources must be restricted to the operations that require them.

Trusted test executors are a logical component of the architecture. They may initially be implemented within `thotd` rather than as independent processes.

## 9.4. Disposable execution environments

Tests that require isolation are executed in disposable environments managed by platform providers.

Each environment contains a Thot platform agent responsible for receiving execution requests from the engine and managing test execution inside the environment.

The platform agent is responsible for:

- Establishing communication with the Thot engine.
- Receiving test execution requests and the required inputs.
- Preparing the execution environment.
- Executing test programs.
- Capturing exit codes, standard output and standard error.
- Collecting generated artifacts and evidence.
- Reporting execution status and results to the engine.

The agent communicates remotely with the engine. Depending on the platform, the communication and transfer of test modules and artifacts can use mechanisms such as VSOCK or shared directories provided by the virtualization platform.

The agent and the test executables have different trust levels. The agent needs sufficient privileges to manage execution inside its own environment, but student code and test programs should run with the minimum privileges necessary. The agent must not expose host credentials or unrestricted host resources to executed tests.

Execution environments are disposable: once the required tests have completed and their results and artifacts have been collected, the provider can destroy the environment.

## 9.5. Infrastructure agents

Some infrastructure operations may require a dedicated host-side agent rather than direct execution by the Thot engine.

The current VirtualBox integration uses a separate VirtualBox infrastructure agent to perform VirtualBox-specific operations on the host. This agent is distinct from the Thot platform agents running inside disposable execution environments.

The distinction is important:

- **Infrastructure agents** perform host-side infrastructure operations, such as managing VirtualBox virtual machines.
- **Platform agents** operate inside execution environments and coordinate the execution of tests.

This separation allows Thot to support different infrastructure technologies without coupling assessment logic to a specific virtualization platform.

## 9.6. Deployment model

The service-based architecture supports several deployment arrangements without changing the responsibilities of the components.

Typical deployments include:

- **Professor workstation:** `thotd`, project storage and the CLI run on the professor's machine. This is suitable for individual or small-scale assessments.
- **Dedicated assessment server:** `thotd` runs on a server that manages projects and execution environments for multiple assessment sessions. Professors access it through the CLI or Web GUI.
- **Virtualized host:** `thotd` runs inside a virtual machine or dedicated environment while platform providers manage execution environments on the underlying infrastructure, provided the required virtualization capabilities are available.

In all cases, the engine remains a service, and clients communicate with it through the HTTP API. The deployment arrangement only determines where the service, project storage and execution infrastructure are located.

## 10. Current implementation and architectural evolution

The architecture described above represents the intended general design of Thot. Not every component or capability is currently implemented.

The following table summarizes the current implementation.

| Component | Current implementation |
|---|---|
| Engine | Rust-based Thot engine |
| CLI | Implemented |
| HTTP API / `thotd` | Implemented |
| Web GUI | Planned |
| Project storage | File-based project model |
| Assessment definition | Implemented project configuration |
| Assessment instances | Student roster and assignment mapping |
| Deliveries | Local folders and Google Drive integration |
| On-demand acquisition and release tests | Architectural direction |
| Assessment runs | Run directories with persisted execution results |
| Student expedients | Project-based result and evidence storage |
| Test execution | External programs and native test modules |
| Test dependencies | Implemented |
| Test requirements for deliverable availability | Architectural direction |
| Assessment rules | Checks, marks, rubrics and grades |
| `kvm-alpine` | Implemented |
| `kvm-debian` | Implemented |
| Local execution platform | Planned |
| Docker execution platform | Planned |
| VirtualBox infrastructure agent | Implemented for daemon-based infrastructure operations |
| Evidence and reports | Project-based persistence and generation |

The implementation is evolving towards a more complete separation between the engine, execution platforms and assessment logic.

The main architectural evolution goals are:

1. Maintain a stable, platform-independent test execution contract.
2. Standardize remote communication between the engine and platform agents.
3. Keep platform agents inside their respective sandbox environments.
4. Separate host-side infrastructure lifecycle management from in-sandbox test execution.
5. Integrate deliverable acquisition and release into the test execution and dependency model.
6. Support explicit test requirements for deliverable availability and other prerequisites.
7. Coordinate deliverable access and cleanup safely across concurrent tests and runs.
8. Keep external source credentials in a trusted host-side context.
9. Expand sandbox platform support without modifying assessment logic.
10. Formalize the separation between assessment definition, instances, deliveries and runs.
11. Ensure that runs preserve sufficient configuration and delivery identity information to remain independently inspectable.
12. Complete recovery and qualification mechanisms for long-running assessments.
13. Introduce the web GUI as an independent client of the engine API.
14. Improve execution resource management and security boundaries.
15. Preserve the project directory as the authoritative source of assessment information.

## 11. Summary

Thot is a modular, project-centred assessment system built around a central orchestration engine.

Its architecture separates three fundamental processes:

1. **Information gathering:** tests execute operations against student deliverables and collect observations and evidence. They can also acquire and release deliverables as required by the assessment workflow.
2. **Assessment:** checks, marks, rubrics and grades interpret those observations and calculate evaluation results.
3. **Orchestration:** the engine coordinates user interaction, test planning, deliverable availability, sandbox execution, assessment and persistence.

The delivery directory is the common storage location for files required by tests. Deliverables can be acquired lazily from external sources and removed when no longer needed. Test requirements prevent execution when required files are unavailable, while assessment rules can distinguish missing submissions from unsuccessful evaluations.

Sandbox platforms isolate test execution from the professor's host environment. Platform providers manage the lifecycle of execution environments, while platform agents run inside those environments and communicate remotely with the engine to control test execution and return results.

The project data model distinguishes between reusable assessment definitions, group-specific assessment instances, physical student deliveries and independent assessment runs.

This allows professors to reuse assessment definitions across groups and academic years, manage student submissions independently, and preserve historical records of every assessment execution without duplicating large deliverables in every run.

The project directory preserves the assessment lifecycle, including configuration, delivery references, execution history, evidence and grades.

This design allows Thot to evolve by adding new interfaces, test modules, execution platforms and assessment methods without compromising the independence of its core components.