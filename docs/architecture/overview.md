# Thot Architecture

## 1. Overview

Thot is an automated assessment system that allows professors to define assessment activities, collect student submissions, execute tests against those submissions, evaluate the results and generate student reports and grades.

An assessment activity is represented by a **project**: a self-contained directory containing its configuration, student information, assignments, deliverables, test definitions, evaluation rules, execution results, evidence and reports.

The system is built around a central **Thot engine**, which coordinates the different components involved in an assessment process:

- User interaction interfaces, such as the command-line interface (CLI) and the future web interface.
- Delivery agents, responsible for obtaining student submissions from different sources.
- Test executables, which collect information about student work.
- Sandbox platforms, which provide isolated environments for executing tests.
- Assessment components, which interpret test results and calculate marks and grades.
- Project storage, which maintains the information generated throughout the assessment lifecycle.

Thot separates the process of gathering information from the process of evaluating it. Tests do not determine whether student work is correct or incorrect. They execute predefined operations and return observations. Subsequent assessment components interpret those observations according to the professor's evaluation criteria.

This separation allows the same tests to be reused with different evaluation criteria, and enables assessment rules to evolve without necessarily modifying the test executables.

The architecture also distinguishes between student-related failures and infrastructure failures. A test failure or an unsuccessful assessment condition may contribute to a student's evaluation, whereas infrastructure failures require attention and must never silently become student marks.

## 2. Architectural principles

The architecture follows these principles:

### 2.1. Project-centred and file-based

A Thot project is a self-contained directory containing everything needed to define, execute and inspect an assessment activity.

Project files are the authoritative source of information. They use standard formats and directory structures that can be inspected and modified with ordinary tools, such as text editors, image viewers and document readers.

This approach provides:

- Portability: projects can be moved between computers and servers.
- Backup and recovery: a project can be backed up using standard filesystem tools.
- Transparency: professors can inspect configurations, results and evidence without requiring a specialized database interface.
- Long-term preservation: an assessment can be archived and consulted after its execution.
- Flexibility: professors can modify project files and evaluation rules when necessary.

The engine may use temporary databases, indexes or caches internally, but these must not become an alternative authoritative source of project information.

### 2.2. Separation of responsibilities

Each component has a well-defined responsibility:

- The engine orchestrates the assessment process.
- User interfaces allow professors to interact with the system.
- Delivery agents obtain student submissions.
- Tests execute operations and collect observations.
- Sandbox platforms provide isolated execution environments.
- Assessment components interpret observations and calculate marks.
- Project storage preserves all relevant information.

Components communicate through defined interfaces and data contracts rather than depending on each other's internal implementation.

### 2.3. Execution isolation

Student deliverables and test programs cannot always be trusted. They may execute arbitrary code, modify files, consume excessive resources or require specific system configurations.

Consequently, tests should normally execute inside disposable, isolated environments.

After an assessment finishes, the professor's host environment should remain in its original state, without residual modifications caused by student code or test execution.

### 2.4. Extensibility

The architecture must support new:

- User interfaces.
- Delivery sources.
- Test executables and native test modules.
- Sandbox platforms.
- Assessment rules and aggregation methods.
- Evidence formats and reporting mechanisms.

Adding a new platform or test type should not require modifying the core assessment model.

### 2.5. Reproducibility and traceability

Every assessment execution should preserve sufficient information to understand and reproduce what happened.

This includes the project configuration used, student submission versions, test versions, execution parameters, observations, generated evidence, assessment results and infrastructure errors.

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

    subgraph INPUT["Input management"]
        PROJECT[Project manager]
        DELIVERY[Delivery agents]
    end

    subgraph EXECUTION["Test execution"]
        TESTS[Test executables]
        PLATFORMS[Sandbox platforms]
    end

    subgraph ASSESSMENT["Assessment"]
        CHECKS[Checks]
        MARKS[Marks]
        RUBRICS[Rubrics]
        GRADES[Grades]
    end

    STORE[(Project storage)]

    Professor --> CLI
    Professor --> WEB
    CLI <--> ENGINE
    WEB <--> ENGINE

    ENGINE <--> PROJECT
    ENGINE <--> DELIVERY
    ENGINE <--> TESTS
    ENGINE <--> PLATFORMS
    ENGINE --> CHECKS
    CHECKS --> MARKS
    MARKS --> RUBRICS
    RUBRICS --> GRADES

    PROJECT <--> STORE
    DELIVERY <--> STORE
    ENGINE <--> STORE
    TESTS --> STORE
    ASSESSMENT --> STORE
```

### 3.1. Thot engine

The Thot engine is the central component of the system.

It coordinates the other components, supervises their execution and manages the assessment lifecycle.

Its responsibilities include:

- Loading and validating project configurations.
- Managing project information, students and assignments.
- Coordinating delivery acquisition.
- Planning assessment tasks and their dependencies.
- Selecting appropriate sandbox platforms for test execution.
- Dispatching tests and monitoring their progress.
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
- Configure assignments and delivery sources.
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

### 3.3. Delivery agents

Delivery agents are responsible for obtaining student submissions from external sources and making them available to the project.

Different agents can support different delivery mechanisms, such as:

- Local directories.
- Google Drive.
- Other cloud storage or learning management systems in the future.

A delivery agent translates the source-specific information into a common representation understood by the engine.

Its responsibilities include:

- Listing available submissions.
- Identifying the student associated with each submission.
- Resolving assignment-to-delivery mappings.
- Downloading or copying the required files.
- Validating the acquired input.
- Preserving information about the original source.
- Creating an assessment input snapshot.

Delivery acquisition must be separated from test execution. Once a submission has been acquired, the assessment process should operate on a stable snapshot rather than depending on a potentially changing external source.

The host retains the credentials required to access external delivery sources. These credentials must not be transferred into student execution environments.

### 3.4. Tests

Tests are executable programs that gather information about student work.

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
- Execute student programs.
- Start or interact with services.
- Collect system information.
- Perform network tests.
- Inspect previous test results.
- Capture screenshots or other evidence.
- Generate documents, diagrams or other artifacts.

Tests can consume either the original student submission or information generated by previous tests.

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

Instructor-provided programs can be stored within the project and executed using the same general test execution contract.

### 3.5. Sandbox platforms

Sandbox platforms provide isolated environments where tests are executed.

They are responsible for ensuring that test execution does not compromise the professor's host environment.

A platform provides an execution environment with its own operating system, installed software, filesystem and configuration.

Each platform contains a **Thot platform agent**, a privileged process responsible for interacting with the engine and controlling operations within that platform.

The agent is the platform-specific interface between the engine and the execution environment.

Its responsibilities include:

- Preparing or reusing the execution environment.
- Creating disposable environments for individual students.
- Configuring access to student deliverables.
- Receiving test execution requests.
- Transferring test modules and supporting files.
- Executing tests.
- Capturing exit codes, stdout and stderr.
- Collecting generated artifacts.
- Reporting execution progress.
- Returning results to the engine.
- Cleaning up temporary resources.
- Reporting infrastructure failures.

The engine communicates with platform agents through a common execution contract. Platform-specific implementation details remain encapsulated within the corresponding agent.

#### Current and planned platforms

The architecture envisages several execution platforms.

| Platform | Description | Status |
|---|---|---|
| `kvm-alpine` | Disposable KVM virtual machines based on an Alpine Linux baseline. | Implemented |
| `kvm-debian` | Disposable KVM virtual machines based on a Debian Linux baseline. | Implemented |
| `local` | Executes tests directly on the host. | Planned |
| `docker-container` | Executes tests inside disposable Docker containers. | Planned |

The local platform is useful for tests that do not execute potentially harmful student code, such as PDF inspection or other document analysis.

It can also be useful when Thot itself is already running inside an appropriately isolated virtual machine.

Docker provides a lighter alternative to full virtual machines for tests that do not require a separate kernel or a complete operating system.

The choice of platform depends on the requirements and security characteristics of each test.

#### KVM platforms

The KVM platforms use disposable virtual machines created from prepared operating system baselines.

The general execution model is:

1. Prepare or validate the platform baseline.
2. Create a disposable clone for a student.
3. Attach or transfer the student submission.
4. Start the guest and its Thot agent.
5. Transfer the required test modules.
6. Execute the requested tests.
7. Collect observations and generated artifacts.
8. Stop and remove the disposable environment.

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
- How to submit an execution request.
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

#### Marks

A mark evaluates a condition or applies a formula to test results and returns a numerical value between `0` and `1`.

Unlike a check, which provides a binary result, a mark allows partial evaluation.

Examples include:

- Assigning a full mark when a specific value is obtained.
- Assigning partial marks according to the number of detected elements.
- Calculating a proportion from a numerical test result.
- Applying a formula to several observations.

Marks provide the numerical results used by rubrics.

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

## 4. Assessment execution workflow

The engine coordinates the complete assessment lifecycle.

An assessment consists of several phases:

1. Project validation.
2. Assessment initialization.
3. Delivery acquisition.
4. Test planning and execution.
5. Result collection.
6. Assessment calculation.
7. Evidence and report generation.

### 4.1. Project validation

Before starting an assessment, the engine validates the project configuration.

Validation includes:

- Project structure and required files.
- Student roster and assignment mapping.
- Delivery source configuration.
- Test definitions and dependencies.
- Availability and compatibility of test modules.
- Assessment rules and aggregation formulas.
- Sandbox platform availability and capabilities.

Configuration errors should be detected before execution whenever possible.

### 4.2. Assessment initialization

The engine creates a new assessment run.

A run represents a specific execution of a project configuration against a particular set of student submissions.

It records the project configuration snapshot and creates the required execution records.

The engine returns a unique run identifier that can be used to inspect its progress and results.

### 4.3. Delivery acquisition

For each student, the engine requests the corresponding submission from the configured delivery agent.

The acquired files are copied or downloaded into a private input snapshot associated with the run.

This ensures that subsequent tests operate on a stable version of the submission.

### 4.4. Test planning and execution

The engine determines which tests must be executed and in which order.

Test definitions may specify dependencies on other tests. A test can consume observations or artifacts generated by a previous test.

Tests are executed sequentially for each student when their dependencies require it.

Different students can be processed concurrently, subject to configurable resource and parallelism limits.

The engine selects an appropriate sandbox platform and sends execution requests to its agent.

The agent prepares the environment, executes the test and returns its observations and artifacts.

### 4.5. Assessment calculation

Once the required test observations are available, the engine evaluates the configured assessment rules.

It executes checks and marks, aggregates their results into rubrics and calculates the corresponding grades.

The assessment process must distinguish between:

- Successful test execution with observations indicating an unsuccessful student result.
- Test execution errors.
- Infrastructure failures that prevent reliable execution.

Infrastructure failures must not be interpreted as student failures or converted into marks.

### 4.6. Evidence and report generation

The engine stores the observations, evidence and assessment results.

It can then generate reports containing:

- Student identification.
- Assessment status.
- Test execution results.
- Checks and marks.
- Rubric results.
- Final grades.
- Supporting evidence.
- Execution errors and relevant diagnostic information.

### 4.7. Execution sequence

The following diagram illustrates the general workflow.

```mermaid
sequenceDiagram
    actor Professor
    participant UI as CLI / Web GUI
    participant Engine as Thot Engine
    participant Project as Project Storage
    participant Delivery as Delivery Agent
    participant Platform as Platform Agent
    participant Guest as Sandbox Environment
    participant Assessment as Assessment Engine

    Professor->>UI: Start assessment
    UI->>Engine: Create run
    Engine->>Project: Snapshot configuration
    Project-->>Engine: Project configuration and run ID
    Engine-->>UI: Run ID

    Engine->>Engine: Validate and plan execution

    loop Each student
        Engine->>Delivery: Acquire assigned submission
        Delivery-->>Engine: Student input snapshot

        loop Each required test
            Engine->>Platform: Execute test request
            Platform->>Guest: Prepare environment and inputs
            Platform->>Guest: Transfer module and execute test
            Guest-->>Platform: Exit code, stdout, stderr and artifacts
            Platform-->>Engine: Observations and progress
            Engine->>Project: Persist test results and evidence
        end

        Engine->>Assessment: Evaluate observations
        Assessment-->>Engine: Checks, marks, rubrics and grades
        Engine->>Project: Persist student assessment
    end

    Engine->>Project: Generate reports and finalize run
    Engine-->>UI: Assessment completed
    UI-->>Professor: Display results
```

## 5. Project data model

Thot is project-centred and file-based.

A project represents one assessment activity and contains all the information necessary to configure, execute and inspect that activity.

The project directory is the authoritative source of information.

A conceptual directory structure is:

```text
project/
├── project.yaml
│
├── students/
│   ├── students.csv
│   └── ...
│
├── assignments/
│   ├── assignments.yaml
│   └── ...
│
├── deliveries/
│   ├── configuration.yaml
│   ├── student-001/
│   ├── student-002/
│   └── ...
│
├── tests/
│   ├── tests.yaml
│   ├── scripts/
│   ├── modules.yaml
│   └── ...
│
├── assessment/
│   ├── checks.yaml
│   ├── marks.yaml
│   ├── rubrics.yaml
│   └── grades.yaml
│
├── runs/
│   ├── run-001/
│   │   ├── run.yaml
│   │   ├── students/
│   │   │   ├── student-001/
│   │   │   │   ├── input/
│   │   │   │   ├── tests/
│   │   │   │   ├── assessment/
│   │   │   │   ├── evidence/
│   │   │   │   └── report/
│   │   │   └── ...
│   │   ├── logs/
│   │   └── reports/
│   └── ...
│
└── reports/
    └── ...
```

This structure is conceptual. The actual implementation can evolve its directory layout while preserving the separation of responsibilities and the project-level organization.

### 5.1. Project configuration

The project configuration defines the assessment activity.

It includes information such as:

- Project identification and metadata.
- Sandbox platform configuration.
- Test definitions and execution parameters.
- Test dependencies and execution order.
- Delivery source configuration.
- Assessment rules.
- Resource limits and execution settings.

Configuration files should use standard, human-readable formats such as YAML or JSON.

### 5.2. Students and assignments

Student information is stored separately from test and assessment definitions.

The roster identifies the students participating in the activity.

Assignments associate students with the corresponding submissions or delivery locations.

This separation allows a project to support multiple assignments or different delivery sources without duplicating student information.

### 5.3. Deliveries

Deliveries contain the student submissions obtained from the configured sources.

The engine creates private snapshots for individual assessment runs, preserving the original submission independently of subsequent changes to external sources.

Large deliverables should remain ordinary files rather than being stored as database blobs.

### 5.4. Test results and evidence

Test results are stored as structured data, accompanied by the original execution output and any generated artifacts.

A test result should identify:

- The test and its version.
- The student and assessment run.
- Execution parameters.
- Execution status.
- Exit code.
- Standard output and standard error.
- Generated artifacts.
- Relevant timestamps and diagnostic information.

Artifacts are stored as ordinary files and referenced from the corresponding test result.

This makes it possible to inspect evidence using standard applications without requiring Thot-specific tools.

### 5.5. Student expedients

Each student has an assessment record, or *expedient*, containing all information relevant to their evaluation.

It brings together:

- Student identification.
- Acquired submissions.
- Test execution history.
- Observations.
- Evidence.
- Checks and marks.
- Rubric results.
- Grades.
- Errors and diagnostic information.

A student expedient should remain independently inspectable and useful for reviewing or justifying an assessment decision.

### 5.6. Assessment runs

An assessment run represents one execution of a project.

Different runs can coexist within the same project, allowing professors to:

- Repeat an assessment after correcting a configuration.
- Re-evaluate updated student submissions.
- Compare different executions.
- Preserve historical assessment results.
- Inspect the configuration and test versions used in each execution.

A run should preserve a snapshot of the relevant project configuration and identify the input versions used.

Execution records should be persisted progressively, rather than only when the entire assessment finishes. This supports monitoring, diagnosis and recovery after interruptions.

## 6. Execution management and reliability

### 6.1. Test dependencies

Tests can depend on previous tests.

For example:

```mermaid
flowchart TD
    A[Import student VM]
    B[Start VM]
    C[Inspect web service]
    D[Capture screenshot]
    E[Stop VM]
    F[Evaluate observations]

    A --> B
    B --> C
    B --> D
    C --> E
    D --> E
    C --> F
    D --> F
```

The engine must respect these dependencies when planning execution.

A test whose prerequisites have not been successfully completed should not execute unless its configuration explicitly allows it.

### 6.2. Parallelism

The engine supports concurrent assessment of different students, subject to configurable limits.

Within an individual student assessment, tests normally execute sequentially according to their dependencies.

This allows Thot to balance execution time against the available CPU, memory, storage and virtualization resources.

Parallelism should be managed centrally by the engine rather than independently by each platform agent.

### 6.3. Execution states

The engine maintains explicit execution states for runs, students and tests.

Typical states include:

- Pending.
- Running.
- Completed.
- Failed.
- Skipped.
- Interrupted.
- Infrastructure error.

The distinction between test outcomes and infrastructure errors is particularly important.

For example, a student test returning a non-zero exit code is a completed test execution. A sandbox that cannot start is an infrastructure error.

The latter must be reported separately and must not automatically affect the student's mark.

### 6.4. Recovery and persistence

The engine must preserve enough execution information to recover from interruptions.

The project storage should record progress incrementally, including completed tests, observations and generated artifacts.

Where possible, recovery should resume from the last consistent execution state rather than restarting the entire assessment.

Updates to important structured files should be performed atomically to avoid partially written results.

Execution logs should provide sufficient information to diagnose failures and understand the sequence of operations.

## 7. Security and isolation

Thot executes programs that may contain student-controlled code. Security is therefore a fundamental architectural concern.

The architecture distinguishes between the trusted host environment, the privileged platform agent and the potentially untrusted test execution environment.

```mermaid
flowchart TB
    subgraph HOST["Professor host - trusted environment"]
        ENGINE[Thot Engine]
        STORE[Project storage]
        CREDS[Delivery credentials]
        AGENT[Privileged platform agent]
    end

    subgraph SANDBOX["Disposable sandbox - isolated environment"]
        GUEST[Guest operating system]
        TEST[Test executables]
        INPUT[Student submission]
        OUTPUT[Generated artifacts]
    end

    ENGINE <--> AGENT
    ENGINE <--> STORE
    ENGINE <--> CREDS

    AGENT <--> GUEST
    GUEST --> TEST
    INPUT --> TEST
    TEST --> OUTPUT
    OUTPUT --> GUEST
```

The following security principles apply:

- Student programs should not execute directly on the professor's host by default.
- Sandbox environments should be disposable.
- The agent should expose only the operations required by the engine.
- Student environments must not have access to delivery credentials.
- Host filesystem access must be explicitly restricted.
- Input files should preferably be exposed read-only.
- Generated output should be collected through controlled mechanisms.
- Resource consumption should be limited wherever the platform supports it.
- Infrastructure operations should be separated from arbitrary test execution.
- The agent must not interpret student-controlled output as privileged commands.

The platform agent is a privileged component and therefore represents an important security boundary. Its communication protocol and exposed operations should be carefully restricted.

The `local` platform is an explicit exception to the normal isolation model. Its use should be limited to tests considered safe for host execution or to environments where the host is already appropriately isolated.

## 8. Platform-specific infrastructure integration

Some assessment activities require managing external infrastructure rather than simply executing a test executable.

A relevant example is the evaluation of student-submitted virtual machines.

In this scenario, Thot needs to import, start, inspect and remove virtual machines using a virtualization provider.

The current daemon architecture delegates VirtualBox operations to a separate VirtualBox agent.

This agent interacts with the VirtualBox host and provides the required infrastructure operations to the engine.

The following diagram illustrates this integration:

```mermaid
flowchart TB
    Professor --> CLI[thot CLI]
    CLI --> API[thotd HTTP API]
    API --> Engine[Assessment engine]

    Engine --> VBoxAgent[VirtualBox agent]
    VBoxAgent --> VBox[VirtualBox host]

    Engine --> Store[Project run store]

    subgraph VM["Student virtual machine"]
        OS[Student operating system]
        WEB[Student web service]
    end

    VBox --> VM
    Engine --> Store
    VBoxAgent --> Engine
```

The VirtualBox agent is distinct from the KVM platform agents. It currently provides infrastructure operations for the daemon-based VirtualBox integration rather than implementing the same general-purpose test execution contract as the KVM platforms.

This distinction is important because managing an external virtual machine and executing tests inside a disposable sandbox are related but different responsibilities.

For example, the current OVA screening workflow checks whether a submitted virtual machine can be imported, started, stopped and removed.

A successful VM start does not establish that its operating system booted successfully. Further tests must independently verify the services and behavior required by the assessment.

In the long term, infrastructure providers should expose explicit, well-defined capabilities so that the engine can distinguish infrastructure management from test execution.

## 9. Deployment architecture

Thot is designed to support different deployment configurations while preserving the same project and assessment model.

### 9.1. Native deployment

In a native deployment, the engine runs directly on the professor's computer or assessment server.

The CLI can interact with the engine directly, while platform agents manage the corresponding execution environments.

This deployment is particularly suitable for local assessment projects that require access to host virtualization or container infrastructure.

### 9.2. Service deployment

The engine can also run as a background service (`thotd`).

It exposes an HTTP API used by the CLI and the future web interface.

The API centralizes project operations and assessment orchestration, allowing multiple user interfaces to share the same engine.

A lightweight web server can serve the web GUI independently of the engine and forward API requests to it.

### 9.3. Deployment overview

```mermaid
flowchart TB
    Professor[Professor]

    subgraph INTERFACES["User interfaces"]
        CLI[thot CLI]
        WEB[Web GUI]
    end

    subgraph SERVICE["Thot service deployment"]
        HTTP[Lightweight web server]
        API[thotd HTTP API]
        ENGINE[Thot engine]
    end

    subgraph PROJECT["Project"]
        CONFIG[Configuration and roster]
        INPUT[Deliveries]
        RESULTS[Results and evidence]
    end

    subgraph PLATFORMS["Execution infrastructure"]
        KVM[KVM platform agent]
        DOCKER[Docker platform agent - future]
        LOCAL[Local platform - future]
    end

    Professor --> CLI
    Professor --> WEB

    CLI <--> API
    WEB <--> HTTP
    HTTP <--> API

    API <--> ENGINE
    ENGINE <--> PROJECT

    ENGINE <--> KVM
    ENGINE <--> DOCKER
    ENGINE <--> LOCAL
```

The deployment model must not impose unnecessary coupling between the engine and the user interface.

The same assessment engine and project format should work regardless of whether the professor uses the CLI, web interface or another future client.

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
| Student management | Implemented |
| Delivery acquisition | Local folders and Google Drive integration |
| Test execution | External programs and native test modules |
| Test dependencies | Implemented |
| Assessment rules | Checks, marks, rubrics and grades |
| `kvm-alpine` | Implemented |
| `kvm-debian` | Implemented |
| Local execution platform | Planned |
| Docker execution platform | Planned |
| VirtualBox agent | Implemented for daemon-based infrastructure operations |
| Evidence and reports | Project-based persistence and generation |

The implementation is evolving towards a more complete separation between the engine, execution platforms and assessment logic.

The main architectural evolution goals are:

1. Maintain a stable, platform-independent test execution contract.
2. Standardize the interface between the engine and platform agents.
3. Expand sandbox platform support without modifying assessment logic.
4. Complete recovery and qualification mechanisms for long-running assessments.
5. Introduce the web GUI as an independent client of the engine API.
6. Improve execution resource management and security boundaries.
7. Preserve the project directory as the authoritative source of assessment information.

## 11. Summary

Thot is a modular, project-centred assessment system built around a central orchestration engine.

Its architecture separates three fundamental processes:

1. **Information gathering:** tests execute operations against student deliverables and collect observations and evidence.
2. **Assessment:** checks, marks, rubrics and grades interpret those observations and calculate evaluation results.
3. **Orchestration:** the engine coordinates user interaction, delivery acquisition, sandbox execution, assessment and persistence.

Sandbox platforms isolate test execution from the professor's host environment, while platform agents provide a common interface for controlling different execution technologies.

The project directory preserves the complete assessment lifecycle, including configuration, student submissions, execution history, evidence and grades.

This design allows Thot to evolve by adding new interfaces, delivery sources, test modules, execution platforms and assessment methods without compromising the independence of its core components.