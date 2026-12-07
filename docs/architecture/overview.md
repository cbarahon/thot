# Thot Architecture

## 1. Overview

Thot is an automated assessment system that allows professors to define assessment activities, collect student submissions, execute tests against those submissions, evaluate the results and generate student reports and grades.

An assessment activity is represented by a **project**: a self-contained directory containing the reusable assessment definition, the configuration for a particular group of students, their deliverables and the results of assessment executions.

The system is built around a central **Thot engine**, which coordinates the different components involved in an assessment process:

- User interaction interfaces, such as the command-line interface (CLI) and the future web interface.
- Delivery agents, responsible for obtaining student submissions from different sources.
- Test executables, which collect information about student work.
- Sandbox platforms, which provide isolated environments for executing tests.
- Assessment components, which interpret test results and calculate marks and grades.
- Project storage, which maintains the information generated throughout an assessment.

Thot separates the process of gathering information from the process of evaluating it. Tests do not determine whether student work is correct or incorrect. They execute predefined operations and return observations. Subsequent assessment components interpret those observations according to the professor's evaluation criteria.

This separation allows the same tests to be reused with different evaluation criteria, and enables assessment rules to evolve without necessarily modifying the test executables.

The architecture also distinguishes between student-related failures and infrastructure failures. A test failure or an unsuccessful assessment condition may contribute to a student's evaluation, whereas infrastructure failures require attention and must not silently become student marks.

## 2. Architectural principles

The architecture follows these principles.

### 2.1. Project-centred and file-based

A Thot project is a self-contained directory containing the information necessary to define, configure, execute and inspect an assessment activity.

Project files are the authoritative source of information. They use standard formats and directory structures that can be inspected and modified with ordinary tools, such as text editors, image viewers and document readers.

This approach provides:

- **Portability:** projects can be moved between computers and servers.
- **Backup and recovery:** a project, or selected parts of it, can be backed up using standard filesystem tools.
- **Transparency:** professors can inspect configurations, results and evidence without requiring a specialized database interface.
- **Reusability:** general assessment definitions can be reused with different student groups and academic years.
- **Flexibility:** professors can modify project files and evaluation rules when necessary.
- **Long-term preservation:** completed assessments can be archived and consulted independently of the current project configuration.

The engine may use temporary databases, indexes or caches internally, but these must not become an alternative authoritative source of project information.

### 2.2. Separation between definition, configuration and execution

A project distinguishes between three levels of information:

- **General configuration:** defines what is being assessed and how the assessment is performed.
- **Actual configuration:** defines which students participate and which deliveries belong to each student.
- **Assessment runs:** record individual executions using a snapshot of the actual configuration.

Deliveries are maintained separately from these configurations and runs.

This separation allows professors to reuse an assessment definition across different groups, years or delivery collections without duplicating tests and evaluation rules.

### 2.3. Separation of responsibilities

Each component has a well-defined responsibility:

- The engine orchestrates the assessment process.
- User interfaces allow professors to interact with the system.
- Delivery agents obtain student submissions.
- Tests execute operations and collect observations.
- Sandbox platforms provide isolated execution environments.
- Platform agents control test execution within their environments.
- Assessment components interpret observations and calculate marks.
- Project storage preserves all relevant information.

Components communicate through defined interfaces and data contracts rather than depending on each other's internal implementation.

### 2.4. Execution isolation

Student deliverables and test programs cannot always be trusted. They may execute arbitrary code, modify files, consume excessive resources or require specific system configurations.

Consequently, tests should normally execute inside disposable, isolated environments.

After an assessment finishes, the professor's host environment should remain in its original state, without residual modifications caused by student code or test execution.

### 2.5. Extensibility

The architecture must support new:

- User interfaces.
- Delivery sources.
- Test executables and native test modules.
- Sandbox platforms.
- Assessment rules and aggregation methods.
- Evidence formats and reporting mechanisms.

Adding a new platform or test type should not require modifying the core assessment model.

### 2.6. Reproducibility and traceability

Every assessment execution should preserve sufficient information to understand what happened and, where possible, reproduce the execution.

This includes:

- The general project configuration used.
- The actual configuration used.
- Student submission versions.
- Test versions.
- Execution parameters.
- Observations and generated evidence.
- Assessment results.
- Infrastructure errors.

A completed run should remain independently inspectable even if the project's current configuration or student roster changes later.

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
        AGENTS[Platform agents]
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
    ENGINE <--> PLATFORMS
    PLATFORMS <--> AGENTS
    AGENTS --> TESTS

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

A delivery agent translates source-specific information into a common representation understood by the engine.

Its responsibilities include:

- Listing available submissions.
- Identifying the student associated with each submission.
- Resolving assignment-to-delivery mappings.
- Downloading or copying the required files.
- Validating the acquired input.
- Preserving information about the original source.
- Making acquired submissions available in the project's delivery storage.

Delivery acquisition must be separated from test execution.

Once a submission has been acquired, the assessment process should operate on a stable snapshot rather than depending on a potentially changing external source.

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

Instructor-provided programs can be stored within the general project configuration and executed using the same general test execution contract.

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
- Providing controlled access to student deliverables.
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
7. Transfer test modules and configure access to student inputs.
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

## 4. Project data model

Thot is project-centred and file-based.

A project represents one assessment activity and contains the reusable assessment definition, its actual configuration, the corresponding student deliveries and the assessment runs.

The data model distinguishes four main elements:

1. General configuration.
2. Actual configuration.
3. Deliveries.
4. Assessment runs.

This distinction is fundamental to project reuse, backup, portability and historical preservation.

### 4.1. General configuration

The general configuration defines the assessment activity independently of the students participating in it.

It describes what must be evaluated and how the evaluation is performed.

It includes:

- Project identification and metadata.
- Sandbox platform requirements and configuration.
- Test definitions and execution parameters.
- Test dependencies and execution order.
- Instructor-provided external test programs.
- Native test module references.
- Checks.
- Marks.
- Rubrics.
- Grades.
- Resource limits and other general execution settings.

The general configuration is intended to be reusable.

For example, a professor can define an activity once and reuse it:

- With different class groups in the same academic year.
- In successive academic years.
- With different student rosters.
- With different sets of student submissions.

Reusing an assessment should not require duplicating its tests, scripts or evaluation rules.

The professor only needs to customize the actual configuration for each group.

The general configuration can evolve independently of existing assessment runs. Completed runs preserve the configuration snapshot used during their execution.

### 4.2. Actual configuration

The actual configuration customizes a general assessment definition for a particular group of students.

It identifies the participants and establishes the relationship between students and their deliveries.

It includes:

- Student roster.
- Student identification information.
- Assignment definitions.
- Associations between students and assignments.
- Associations between students, assignments and deliveries.
- Delivery source references or other relevant mapping information.

For example, the same general configuration can be used with two different groups:

```mermaid
flowchart TB
    GENERAL["General configuration<br/>Tests, checks, marks, rubrics and grades"]

    subgraph GROUP1["Actual configuration - Group A"]
        A1[Student A1]
        A2[Student A2]
        A3[Student A3]
    end

    subgraph GROUP2["Actual configuration - Group B"]
        B1[Student B1]
        B2[Student B2]
        B3[Student B3]
    end

    GENERAL --> GROUP1
    GENERAL --> GROUP2
```

Each group has its own student roster and delivery associations, but both reuse the same assessment definition.

Changing the student list or delivery mappings does not require modifying the general configuration.

The actual configuration is the source used when creating a new assessment run.

### 4.3. Deliveries

Deliveries contain the physical files submitted by students.

They are stored separately from the assessment configuration and assessment runs.

For activities involving physical deliverables, such as ZIP files, scripts, documents, virtual machine images or other files, a dedicated delivery directory contains the submissions.

The actual configuration associates students and assignments with the corresponding delivery locations.

Deliveries can originate from:

- Local directories.
- Google Drive.
- Other supported delivery sources.

Delivery agents acquire the submissions and place them in the project's delivery storage, or make them available through an equivalent managed storage mechanism.

Keeping deliveries independent from runs provides several advantages:

- The same submission can be evaluated multiple times.
- Different assessment configurations can reference the same deliverable.
- Professors can replace or update submissions without modifying the general configuration.
- Deliveries can be backed up independently.
- Large deliverable files do not need to be duplicated in every assessment run.

When a run is created, the engine must identify the exact delivery version used and preserve a stable input snapshot or an equivalent immutable reference.

This ensures that subsequent modifications to the delivery directory do not silently change the historical meaning of a completed run.

### 4.4. Assessment runs

An assessment run represents one execution of the project.

Every time the professor executes `thot run`, the engine creates a new run structure.

A run contains:

- A snapshot of the general configuration used.
- A copy of the actual configuration used.
- The identification of the deliveries used.
- Student expedients.
- Test execution results.
- Test logs and observations.
- Generated evidence and artifacts.
- Assessment results.
- Rubric marks.
- Student grades.
- Reports.
- Execution logs and diagnostic information.

The actual configuration is copied into the run so that changes to the current roster, assignments or delivery mappings do not affect historical results.

The general configuration should also be versioned or snapshotted sufficiently to reconstruct the exact assessment definition used.

Similarly, the run must preserve the identity or snapshot of the actual student submissions used during execution.

A completed run should be independently inspectable, even if the current project configuration has changed significantly.

#### Student expedients

Each student has an assessment record, or *expedient*, inside the run.

It contains all information relevant to that student's evaluation:

- Student identification.
- Assignment information.
- Acquired submission references.
- Test execution history.
- Observations.
- Evidence.
- Checks and marks.
- Rubric results.
- Grades.
- Errors and diagnostic information.

The student expedient should remain independently inspectable and useful for reviewing or justifying an assessment decision.

### 4.5. Conceptual directory structure

A possible project structure is:

```text
project/
│
├── project.yaml
│
├── config/
│   ├── tests.yaml
│   ├── modules.yaml
│   ├── checks.yaml
│   ├── marks.yaml
│   ├── rubrics.yaml
│   ├── grades.yaml
│   ├── sandbox.yaml
│   └── extern/
│       ├── test_vm.py
│       ├── test_web.py
│       └── ...
│
├── actual/
│   ├── students.csv
│   ├── assignments.yaml
│   └── ...
│
├── deliveries/
│   ├── assignment-01/
│   │   ├── student-001.zip
│   │   ├── student-002.zip
│   │   └── ...
│   └── assignment-02/
│       ├── student-001.ova
│       ├── student-002.ova
│       └── ...
│
├── runs/
│   ├── run-001/
│   │   ├── run.yaml
│   │   │
│   │   ├── config/
│   │   │   └── ...
│   │   │
│   │   ├── actual/
│   │   │   ├── students.csv
│   │   │   ├── assignments.yaml
│   │   │   └── ...
│   │   │
│   │   ├── students/
│   │   │   ├── student-001/
│   │   │   │   ├── input/
│   │   │   │   ├── tests/
│   │   │   │   ├── assessment/
│   │   │   │   ├── evidence/
│   │   │   │   └── report/
│   │   │   │
│   │   │   ├── student-002/
│   │   │   │   └── ...
│   │   │
│   │   ├── logs/
│   │   ├── reports/
│   │   └── grades/
│   │
│   └── run-002/
│       └── ...
│
└── reports/
    └── ...
```

This structure is conceptual. The actual implementation can evolve its directory layout while preserving the separation of responsibilities.

In particular:

- `config/` contains the reusable general assessment definition.
- `actual/` contains the current group-specific configuration.
- `deliveries/` contains the physical student submissions.
- `runs/` contains independent historical executions.

The exact division of configuration files between `project.yaml` and the `config/` directory can evolve without changing the conceptual model.

### 4.6. Reuse, backup and portability

The separation of project data allows professors to operate on different parts of an assessment independently.

For example:

| Required operation | Relevant project information |
|---|---|
| Reuse an assessment in another academic year | General configuration |
| Apply the same assessment to another class | General configuration plus new actual configuration |
| Change the participating students | Actual configuration |
| Replace student submissions | Deliveries and actual delivery mappings |
| Review a previous assessment | Corresponding run |
| Archive a completed assessment | Run, including its snapshots and required delivery inputs |
| Backup the complete activity | Entire project directory |
| Reuse tests and evaluation criteria | General configuration |

A project can therefore be maintained as a reusable assessment template, with group-specific configurations and independent assessment runs.

Care must be taken when archiving only part of a project: a run must retain or reference all required inputs, configuration snapshots and evidence to remain independently meaningful.

## 5. Assessment execution workflow

The engine coordinates the complete assessment lifecycle.

An assessment consists of several phases:

1. Project validation.
2. Assessment initialization.
3. Actual configuration snapshot.
4. Delivery acquisition or resolution.
5. Test planning and execution.
6. Result collection.
7. Assessment calculation.
8. Evidence and report generation.

### 5.1. Project validation

Before starting an assessment, the engine validates the project configuration.

Validation includes:

- Project structure and required files.
- General configuration.
- Student roster and assignment mapping.
- Delivery source configuration.
- Test definitions and dependencies.
- Availability and compatibility of test modules.
- Assessment rules and aggregation formulas.
- Sandbox platform availability and capabilities.

Configuration errors should be detected before execution whenever possible.

### 5.2. Assessment initialization

The engine creates a new assessment run.

The run receives a unique identifier and records the relevant configuration versions.

The engine creates a snapshot of the actual configuration, including the student roster and assignment-to-delivery associations.

The general configuration is also versioned or snapshotted to preserve the assessment definition.

### 5.3. Delivery acquisition

For each student, the engine resolves the corresponding submission through the configured delivery agent or the local delivery directory.

The acquired files are made available as a stable input snapshot associated with the run.

This ensures that subsequent tests operate on a consistent version of the submission.

The run must retain enough information to identify or recover the exact submission used, even if the original delivery is subsequently modified.

### 5.4. Test planning and execution

The engine determines which tests must be executed and in which order.

Test definitions may specify dependencies on other tests. A test can consume observations or artifacts generated by a previous test.

Tests are executed sequentially for each student when their dependencies require it.

Different students can be processed concurrently, subject to configurable resource and parallelism limits.

The engine selects an appropriate sandbox platform and requests an execution environment from its provider.

Once the environment is available, the platform agent inside the sandbox establishes communication with the engine.

The engine sends execution requests and the required test modules and inputs to the agent.

The agent executes the tests and returns their observations and artifacts.

### 5.5. Assessment calculation

Once the required test observations are available, the engine evaluates the configured assessment rules.

It executes checks and marks, aggregates their results into rubrics and calculates the corresponding grades.

The assessment process must distinguish between:

- Successful test execution with observations indicating an unsuccessful student result.
- Test execution errors.
- Infrastructure failures that prevent reliable execution.

Infrastructure failures must not be interpreted as student failures or converted into marks.

### 5.6. Evidence and report generation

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

### 5.7. Execution sequence

The following diagram illustrates the general workflow.

```mermaid
sequenceDiagram
    actor Professor
    participant UI as CLI / Web GUI
    participant Engine as Thot Engine
    participant Project as Project Storage
    participant Delivery as Delivery Agent
    participant Provider as Platform Provider
    participant Agent as Sandbox Platform Agent
    participant Guest as Sandbox Environment
    participant Assessment as Assessment Engine

    Professor->>UI: Start assessment
    UI->>Engine: thot run
    Engine->>Project: Read general and actual configuration
    Engine->>Project: Create run and snapshot configuration
    Project-->>Engine: Run ID
    Engine-->>UI: Run ID

    Engine->>Engine: Validate and plan execution

    loop Each student
        Engine->>Delivery: Acquire or resolve assigned submission
        Delivery-->>Engine: Delivery reference / input snapshot
        Engine->>Project: Record input identity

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

        Engine->>Assessment: Evaluate observations
        Assessment-->>Engine: Checks, marks, rubrics and grades
        Engine->>Project: Persist student expedient

        Engine->>Provider: Destroy disposable environment
        Provider->>Guest: Stop and remove environment
    end

    Engine->>Project: Generate reports and finalize run
    Engine-->>UI: Assessment completed
    UI-->>Professor: Display results
```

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

The run storage should record progress incrementally, including completed tests, observations and generated artifacts.

Where possible, recovery should resume from the last consistent execution state rather than restarting the entire assessment.

Updates to important structured files should be performed atomically to avoid partially written results.

Execution logs should provide sufficient information to diagnose failures and understand the sequence of operations.

### 6.5. Run immutability and historical integrity

A run represents a historical assessment execution.

Its configuration snapshots, student mappings, test observations and grades should not change when the current project configuration is modified.

If a professor wants to perform a new assessment after modifying tests, students or evaluation rules, the engine creates another run.

Corrections to an existing run, where permitted, should be explicitly recorded rather than silently replacing historical information.

This ensures that assessment decisions can be traced back to the configuration and inputs that produced them.

## 7. Security and isolation

Thot executes programs that may contain student-controlled code. Security is therefore a fundamental architectural concern.

The architecture distinguishes between:

- The trusted professor host.
- The Thot engine.
- Host-side infrastructure providers.
- The sandbox environment.
- The privileged platform agent inside the sandbox.
- Potentially untrusted test executables and student code.

```mermaid
flowchart TB
    subgraph HOST["Professor host - trusted environment"]
        ENGINE[Thot Engine]
        STORE[Project storage]
        CREDS[Delivery credentials]
        PROVIDER[Host-side platform provider]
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
    ENGINE <--> CREDS
    ENGINE <--> PROVIDER

    PROVIDER --> SANDBOX
    AGENT <-->|Authenticated remote channel| ENGINE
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
- Student environments must not have access to delivery credentials.
- Host filesystem access must be explicitly restricted.
- Input files should preferably be exposed read-only.
- Generated output should be collected through controlled mechanisms.
- Resource consumption should be limited wherever the platform supports it.
- Infrastructure operations should be separated from arbitrary test execution.
- The agent must not interpret student-controlled output as privileged commands.
- Agent communication must be authenticated and restricted.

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

## 9. Deployment architecture

Thot is designed to support different deployment configurations while preserving the same project and assessment model.

### 9.1. Native deployment

In a native deployment, the engine runs directly on the professor's computer or assessment server.

The CLI can interact with the engine directly, while platform providers manage the corresponding execution environments.

Platform agents run inside their respective sandboxes and communicate with the engine.

This deployment is particularly suitable for local assessment projects that require access to host virtualization or container infrastructure.

### 9.2. Service deployment

The engine can also run as a background service (`thotd`).

It exposes an HTTP API used by the CLI and the future web interface.

The API centralizes project operations and assessment orchestration, allowing multiple user interfaces to share the same engine.

A lightweight web server can serve the web GUI independently of the engine and forward API requests to it.

Sandbox platform agents communicate with the engine through their own remote execution channel, independently of the professor's user interface.

### 9.3. Deployment overview

```mermaid
flowchart TB
    Professor[Professor]

    subgraph INTERFACES["User interfaces"]
        CLI[thot CLI]
        WEB[Web GUI]
    end

    subgraph SERVICE["Thot engine deployment"]
        HTTP[Lightweight web server]
        API[thotd HTTP API]
        ENGINE[Thot engine]
    end

    subgraph PROJECT["Project storage"]
        GENERAL[General configuration]
        ACTUAL[Actual configuration]
        DELIVERIES[Deliveries]
        RUNS[Assessment runs]
    end

    subgraph INFRA["Host infrastructure"]
        KVM_PROVIDER[Libvirt / KVM provider]
        DOCKER_PROVIDER[Docker provider - future]
    end

    subgraph GUEST["Disposable sandbox"]
        AGENT[Thot platform agent]
        TESTS[Test executables]
    end

    Professor --> CLI
    Professor --> WEB

    CLI <--> API
    WEB <--> HTTP
    HTTP <--> API

    API <--> ENGINE

    ENGINE <--> GENERAL
    ENGINE <--> ACTUAL
    ENGINE <--> DELIVERIES
    ENGINE <--> RUNS

    ENGINE <--> KVM_PROVIDER
    ENGINE <--> DOCKER_PROVIDER

    KVM_PROVIDER --> GUEST
    DOCKER_PROVIDER --> GUEST

    AGENT <--> ENGINE
    AGENT --> TESTS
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
| General configuration | Implemented project configuration |
| Actual configuration | Student roster and assignment mapping |
| Deliveries | Local folders and Google Drive integration |
| Assessment runs | Run directories with persisted execution results |
| Student expedients | Project-based result and evidence storage |
| Test execution | External programs and native test modules |
| Test dependencies | Implemented |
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
5. Expand sandbox platform support without modifying assessment logic.
6. Formalize the separation between general configuration, actual configuration, deliveries and runs.
7. Ensure that runs preserve sufficient snapshots to remain independently inspectable.
8. Complete recovery and qualification mechanisms for long-running assessments.
9. Introduce the web GUI as an independent client of the engine API.
10. Improve execution resource management and security boundaries.
11. Preserve the project directory as the authoritative source of assessment information.

## 11. Summary

Thot is a modular, project-centred assessment system built around a central orchestration engine.

Its architecture separates three fundamental processes:

1. **Information gathering:** tests execute operations against student deliverables and collect observations and evidence.
2. **Assessment:** checks, marks, rubrics and grades interpret those observations and calculate evaluation results.
3. **Orchestration:** the engine coordinates user interaction, delivery acquisition, sandbox execution, assessment and persistence.

Sandbox platforms isolate test execution from the professor's host environment. Platform providers manage the lifecycle of execution environments, while platform agents run inside those environments and communicate remotely with the engine to control test execution and return results.

The project data model distinguishes between reusable general configuration, group-specific actual configuration, physical student deliveries and independent assessment runs.

This allows professors to reuse assessment definitions across groups and academic years, manage student submissions independently, and preserve complete historical records of every assessment execution.

The project directory preserves the complete assessment lifecycle, including configuration, student submissions, execution history, evidence and grades.

This design allows Thot to evolve by adding new interfaces, delivery sources, test modules, execution platforms and assessment methods without compromising the independence of its core components.