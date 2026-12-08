# Thot Architecture

## 1. Overview

Thot is an automated assessment system that allows professors to define assessment activities, manage student submissions, execute tests against those submissions, evaluate the results and generate student reports and grades.

An assessment activity is represented by a **project**: a self-contained directory containing the reusable assessment definition, one or more configurations for particular groups of students, their deliverables and the results of assessment executions.

Thot is designed primarily to run on a professor's computer. It is an occasionally used tool: the professor starts it when an assessment activity needs to be performed, and its execution components terminate when the operation is complete. It does not require a permanently running assessment service.

The system is built around a central **Thot engine**, which coordinates the different components involved in an assessment process:

- User interaction interfaces, such as the command-line interface (CLI) and the future Web GUI.
- Independent tools for project validation, inspection, reporting and analysis.
- Test executables, which collect information about student work and can manage the availability of deliverables.
- Sandbox platforms, which provide isolated environments for executing tests.
- Platform agents, which control test execution within sandbox environments.
- Host-side infrastructure providers and helpers, which manage virtual machines and containers.
- Assessment components, which interpret test results and calculate marks and grades.
- Project storage, which maintains configurations, deliverables and information generated throughout an assessment.

The engine is launched on demand by the CLI or GUI. It executes as an ordinary user process whenever possible, coordinates the assessment and persists its state and results in the project directory. When the operation finishes, the engine terminates.

Other Thot tools do not require the engine to be running. They can inspect project data directly to generate reports, calculate statistics, analyse results or manage project information.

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

The engine and other tools may use temporary databases, indexes or caches internally, but these must not become an alternative authoritative source of project information.

### 2.2. On-demand execution

Thot is not designed as a permanently running service.

Its main execution model is based on short-lived processes launched when the professor requests an operation.

The assessment engine is started for a specific operation, normally an assessment run. It remains active while the operation is in progress, persists its execution state and terminates when the operation finishes.

Other operations, such as project validation, report generation, statistics or project inspection, are performed by independent tools without starting the assessment engine.

This model provides several benefits:

- No permanent engine process consuming memory and other resources.
- No need to install or maintain a continuously running assessment daemon.
- Simpler installation and removal.
- Clearer ownership of execution processes.
- Easier resource accounting and cleanup.
- Independent use of project analysis and reporting tools.

The engine must nevertheless support long-running assessments. The launcher must be able to supervise an engine process, report progress, handle cancellation and, when necessary, allow execution to continue independently of the original terminal or GUI session.

### 2.3. Resource efficiency

Thot is designed to operate on a professor's workstation, where resources are shared with other applications and activities.

All components must minimise their consumption of:

- CPU time.
- RAM.
- Disk space.
- Network bandwidth.
- Background processes.
- Persistent system resources.

Resources should be allocated only when needed and released as soon as possible.

Examples include:

- Starting the engine only when an operation requires it.
- Creating virtual machines and containers only when tests need them.
- Removing disposable environments after their results have been collected.
- Downloading large student submissions only when required.
- Releasing large deliverables after their last consumer has finished.
- Avoiding unnecessary duplication of virtual disks, base images and other large files.
- Limiting the number of concurrent student executions according to available resources.
- Avoiding permanent background services when an on-demand process is sufficient.

Resource limits should be configurable. The system should support limits for parallel executions, CPU, memory, disk space, execution time and other resources where the underlying platform allows them.

The default configuration should be conservative and suitable for a typical professor's computer.

### 2.4. Userspace-first operation

Thot components should operate with the privileges of the professor's user account whenever possible.

Creating and managing virtual machines, containers, files and other execution resources should use userspace mechanisms rather than requiring root privileges.

Examples include:

- User-scoped libvirt connections where appropriate.
- Rootless Podman or Docker configurations.
- User-owned virtual machine storage.
- User-owned project directories.
- User-scoped processes and temporary directories.
- Restricted access to host resources through explicitly authorized interfaces.

Operations that genuinely require elevated privileges must be delegated to a narrowly scoped helper or infrastructure manager.

The entire engine must never need to run as root merely because one of its providers requires a privileged host operation.

Running as an ordinary user does not automatically guarantee isolation. Access to interfaces such as a rootful Docker socket or unrestricted system libvirt can provide extensive host privileges. Providers must therefore consider the effective permissions of the interfaces they use, not merely the UID of the process.

### 2.5. Project-local artifact management

All project-specific artifacts created by Thot should be stored in dedicated locations within the project directory.

This includes:

- Virtual machine definitions and configuration.
- Virtual disks and snapshots.
- Disposable virtual machines.
- Containers and their project-specific writable storage.
- Temporary execution environments.
- Test input and output files.
- Evidence and generated artifacts.
- Logs and diagnostic information.
- Intermediate files and temporary results.
- Downloaded student submissions.

This principle makes the project the natural boundary for resource ownership and cleanup.

A professor should be able to identify which resources belong to a project and remove them by archiving or deleting the project, without having to search the host for scattered Thot resources.

The system should avoid creating project-specific resources in global or system-wide locations, such as default virtualization storage directories, unless there is a specific technical reason and the resource is explicitly registered and managed.

#### Shared resources and caches

Project-local storage should not lead to unnecessary duplication of large, reusable resources.

Some resources can be shared between projects, for example:

- Immutable Alpine or Debian base images.
- Downloaded installation packages.
- Reusable container images.
- Native test module caches.
- Other immutable platform assets.

These resources may be stored in a user-owned shared cache outside individual project directories.

Shared resources must be:

- Explicitly identified as shared caches or reusable assets.
- Stored in user-owned locations rather than system-wide locations whenever possible.
- Immutable while in use, or protected against concurrent modification.
- Versioned or fingerprinted to avoid accidental incompatibility.
- Removable through an explicit cache cleanup operation.

A shared resource must never be confused with a project-specific disposable artifact.

#### Runtime state

Some operating-system runtime resources, such as Unix sockets, locks and temporary process metadata, may need to be stored in standard runtime locations such as `$XDG_RUNTIME_DIR`.

These are not persistent project artifacts. They must be temporary, uniquely associated with the relevant operation and removed when no longer needed.

The project directory remains the location for persistent execution artifacts and information required to inspect or reproduce an assessment.

### 2.6. Separation between definition, instance and execution

A project distinguishes between four main elements:

- **Assessment definition:** defines what is being assessed and how the assessment is performed.
- **Assessment instances:** configure the definition for particular groups of students, including their assignments and delivery references.
- **Deliveries:** contain the physical files needed by tests. These files can be acquired on demand and released when no longer needed.
- **Assessment runs:** record individual executions using snapshots of the relevant definition and instance.

This separation allows professors to reuse an assessment definition across different groups, years or delivery collections without duplicating tests and evaluation rules.

### 2.7. Separation of responsibilities

Each component has a well-defined responsibility:

- The frontend launches operations and presents information to the professor.
- Independent tools perform project management, inspection, reporting and analysis.
- The engine orchestrates assessment execution.
- Tests execute operations, collect observations and can manage deliverable availability.
- Sandbox platforms provide isolated execution environments.
- Platform providers manage the lifecycle of those environments.
- Platform agents control test execution within their environments.
- Host infrastructure helpers perform restricted host operations when required.
- Assessment components interpret observations and calculate marks.
- Project storage preserves all relevant information.

There is no separate delivery-agent subsystem. Acquiring, preparing and releasing deliverables are operations performed by tests as part of the assessment workflow.

Components communicate through defined interfaces and data contracts rather than depending on each other's internal implementation.

### 2.8. Execution isolation

Student deliverables and test programs cannot always be trusted. They may execute arbitrary code, modify files, consume excessive resources or require specific system configurations.

Consequently, tests should normally execute inside disposable, isolated environments.

After an assessment finishes, the professor's host environment should remain in its original state, without residual modifications caused by student code or test execution.

Operations that require access to trusted host resources, such as downloading files using professor credentials, must be performed in an appropriately restricted trusted context rather than exposing those credentials to student execution environments.

### 2.9. Extensibility

The architecture must support new:

- User interfaces.
- Independent project-management and analysis tools.
- Test executables and native test modules.
- Deliverable acquisition and management operations implemented as tests.
- Sandbox platforms.
- Infrastructure providers.
- Assessment rules and aggregation methods.
- Evidence formats and reporting mechanisms.

Adding a new platform or test type should not require modifying the core assessment model.

### 2.10. Reproducibility and traceability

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
- The identity and location of project-specific execution resources.

A completed run should remain independently inspectable even if the project's current configuration or student roster changes later.

The run records the identity of the deliverables used, but does not necessarily preserve copies of their contents. The professor is responsible for managing deliverable retention and versioning.

## 3. Main components

Thot is organized as a collection of tools and reusable components. The CLI and GUI act as frontends, while the assessment engine and other tools are launched on demand.

```mermaid
flowchart TB
    Professor[Professor]

    subgraph FRONTEND["User interaction"]
        CLI[thot CLI]
        GUI[Web GUI]
        LAUNCHER[Operation launcher]
    end

    subgraph TOOLS["Independent tools"]
        VALIDATE[Project validator]
        REPORTS[Report generator]
        STATS[Statistics and analysis]
        INSPECT[Project inspector]
    end

    subgraph EXECUTION["On-demand assessment execution"]
        ENGINE[Thot engine]
        TESTS[Test executables]
        PROVIDERS[Platform providers]
        AGENTS[Platform agents]
    end

    subgraph INFRA["Host infrastructure management"]
        HELPER[Privileged helpers]
        VIRTUALIZATION[KVM / libvirt / Docker / VirtualBox]
    end

    subgraph ASSESSMENT["Assessment"]
        CHECKS[Checks]
        MARKS[Marks]
        RUBRICS[Rubrics]
        GRADES[Grades]
    end

    PROJECT[("Project directory")]

    Professor --> CLI
    Professor --> GUI
    CLI --> LAUNCHER
    GUI --> LAUNCHER

    CLI --> VALIDATE
    CLI --> REPORTS
    CLI --> STATS
    CLI --> INSPECT

    VALIDATE <--> PROJECT
    REPORTS <--> PROJECT
    STATS <--> PROJECT
    INSPECT <--> PROJECT

    LAUNCHER --> ENGINE
    ENGINE <--> PROJECT
    ENGINE --> TESTS
    ENGINE <--> PROVIDERS
    PROVIDERS --> HELPER
    HELPER --> VIRTUALIZATION

    PROVIDERS --> AGENTS
    AGENTS --> TESTS

    ENGINE --> CHECKS
    CHECKS --> MARKS
    MARKS --> RUBRICS
    RUBRICS --> GRADES

    TESTS --> PROJECT
    ASSESSMENT --> PROJECT
```

### 3.1. Thot engine

The Thot engine is the central component responsible for coordinating assessment execution.

It is a process launched on demand by the CLI or GUI. It is not a permanently running system service.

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
- Coordinating host infrastructure operations through platform providers and restricted helpers.
- Exposing an execution interface to the launcher and other clients.

The engine should not implement platform-specific operations or embed the internal logic of individual tests. Instead, it delegates these responsibilities to specialized components through well-defined interfaces.

The engine is implemented primarily in Rust.

#### Process lifecycle

The normal lifecycle is:

1. The frontend receives an operation request.
2. The launcher validates the request and prepares the execution context.
3. The launcher starts the engine process.
4. The engine performs the requested operation.
5. The engine persists execution state and results.
6. The engine releases resources and performs cleanup.
7. The engine exits and returns an operation status to the launcher.

For an assessment, the engine normally remains active until the run is completed or interrupted.

The launcher can supervise the engine as a child process. It should be possible to display progress, request cancellation and report the final status.

For long-running assessments, the launcher may optionally detach the engine from the original terminal or GUI session. In that case, the engine must continue to persist its state independently and provide a way to inspect or resume the operation later.

The engine should be independently executable and must not depend on the lifetime of a particular CLI or GUI implementation.

#### Execution interface

The engine can expose an execution interface to the launcher and other clients.

For local operation, this interface may use:

- Standard input and output.
- A local Unix socket.
- A loopback HTTP API.
- Another suitable local IPC mechanism.

The choice of transport is an implementation detail. The architecture must not require a permanently running HTTP service.

An HTTP API can still be useful for the Web GUI, progress reporting and future integrations. It should be started only for the lifetime of the relevant operation or local application session.

### 3.2. User interaction and operation launcher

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
- Calculate statistics and analyse results.
- Archive or clean project resources.

The CLI is also the primary operation launcher.

When the professor invokes an operation, the CLI determines which tool is required and launches it with the appropriate arguments and execution context.

For example:

```text
thot validate project/
thot run project/
thot reports generate project/
thot stats project/
thot inspect project/
```

Only operations that require assessment orchestration launch the engine.

Other commands operate directly on project data using shared Thot libraries.

#### Web GUI

A web-based graphical interface is planned for future development.

It will provide functionality equivalent to the CLI, using the same project model and operation interfaces.

The Web GUI should remain independent of the engine implementation. Its presentation layer should also be customizable, allowing institutions or professors to adapt its appearance and potentially extend its interface.

For local use, the GUI can run with a lightweight local backend or launcher. When the professor starts an assessment, that backend launches the engine process and supervises it.

The GUI backend does not need to remain active permanently. It can be started when the GUI is opened and stopped when the application is closed.

A remote Web GUI would require a backend running on the computer that owns the project and execution infrastructure. A browser on another computer cannot launch processes on the professor's workstation directly.

Remote multi-user operation is a possible future deployment model, but it is not the primary target of the initial architecture.

#### Operation launcher

The launcher is responsible for starting and supervising the appropriate tool.

Its responsibilities include:

- Resolving the project directory and operation parameters.
- Checking whether the requested operation is valid.
- Preparing environment variables and process configuration.
- Starting the appropriate executable.
- Forwarding progress and diagnostic information to the frontend.
- Handling cancellation requests.
- Collecting the final exit status.
- Ensuring that child processes are not left running unintentionally.

The launcher normally runs with the professor's user identity.

It must not be responsible for implementing assessment logic or directly managing virtualization infrastructure.

### 3.3. Independent project tools

Not every operation requires the assessment engine.

Thot should provide independent tools that read or modify project information using shared Rust libraries.

Examples include:

| Tool | Responsibility | Requires engine? |
|---|---|---|
| `thot validate` | Validate project configuration | No |
| `thot students` | Manage student information | No |
| `thot deliveries` | Inspect and manage delivery references and files | No |
| `thot inspect` | Inspect runs, tests and student expedients | No |
| `thot reports` | Generate student and group reports | No |
| `thot stats` | Calculate statistics and analyse results | No |
| `thot archive` | Archive or export project data | No |
| `thot run` | Execute an assessment | Yes |

These tools should be independent of the engine process.

They can use shared libraries for reading configuration, interpreting results and accessing project data. They should not duplicate the engine's assessment logic.

The project directory is the interface between these tools.

Only the engine should write active assessment execution state during a run. Other tools should normally operate on completed runs or use read-only access while an assessment is active.

This prevents concurrent modifications and makes the project structure useful to external analysis tools.

### 3.4. Deliverables and delivery lifecycle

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

### 3.5. Tests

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

### 3.6. Sandbox platforms and platform providers

Sandbox platforms provide isolated environments where tests can execute.

A platform provider is responsible for managing the lifecycle of these environments. It is a host-side component used by the engine, not a separate assessment engine.

Examples include:

- `kvm-alpine`: Disposable Alpine Linux virtual machines using KVM/libvirt.
- `kvm-debian`: Disposable Debian virtual machines using KVM/libvirt.
- `docker-container` (planned): Disposable Docker or compatible containers.
- `local` (planned): Direct execution on the host for operations considered safe or when Thot itself runs inside an appropriately isolated environment.

A provider is responsible for:

- Checking platform availability and capabilities.
- Preparing or locating suitable baseline images.
- Creating disposable execution environments.
- Configuring input and output access.
- Starting and stopping environments.
- Establishing communication with platform agents.
- Collecting execution results and artifacts.
- Destroying disposable environments.
- Recording infrastructure errors and cleanup failures.

The provider should use userspace mechanisms wherever possible.

For example, KVM providers should prefer user-scoped libvirt connections when these satisfy the required capabilities. Container providers should prefer rootless container runtimes.

The provider must also ensure that project-specific resources are stored in the project's designated runtime directories rather than scattered throughout the host.

#### Platform agents

Each disposable execution environment contains a Thot platform agent responsible for receiving execution requests from the engine and managing test execution inside the environment.

The platform agent is responsible for:

- Establishing communication with the Thot engine.
- Receiving test execution requests and required inputs.
- Preparing the execution environment.
- Executing test programs.
- Capturing exit codes, standard output and standard error.
- Collecting generated artifacts and evidence.
- Reporting execution status and results to the engine.

The agent communicates remotely with the engine. Depending on the platform, communication and transfer of test modules and artifacts can use mechanisms such as VSOCK or shared directories provided by the virtualization platform.

The agent and the test executables have different trust levels. The agent needs sufficient privileges to manage execution inside its own environment, but student code and test programs should run with the minimum privileges necessary. The agent must not expose host credentials or unrestricted host resources to executed tests.

#### KVM platforms

The KVM platforms use disposable virtual machines created from prepared operating system baselines.

The general execution model is:

1. Prepare or validate the platform baseline.
2. Create a disposable clone for a student.
3. Store the VM definition and writable virtual disks in the project's runtime directory.
4. Configure the guest and its communication channel.
5. Start the guest.
6. Start or activate the Thot platform agent inside the guest.
7. Establish communication between the agent and the engine.
8. Transfer test modules and configure access to required student inputs.
9. Execute the requested tests.
10. Collect observations and generated artifacts.
11. Stop and remove the disposable environment.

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

### 3.7. Assessment components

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
- Project-specific execution artifacts and resource metadata.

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

### 4.5. Project-specific runtime artifacts

Virtual machines, containers and other execution resources are artifacts of an assessment run.

They must be stored in dedicated project directories rather than default system-wide storage locations.

A possible arrangement is:

```text
runs/
└── run-001/
    ├── run.yaml
    ├── definition/
    ├── instance/
    ├── students/
    ├── logs/
    ├── reports/
    ├── grades/
    │
    └── runtime/
        ├── platforms/
        │   ├── kvm-alpine/
        │   │   ├── student-001/
        │   │   │   ├── vm.xml
        │   │   │   ├── disk.qcow2
        │   │   │   └── agent/
        │   │   └── student-002/
        │   │       └── ...
        │   │
        │   └── docker-container/
        │       └── ...
        │
        ├── temporary/
        └── manifests/
```

The exact directory structure can evolve, but the following rules should apply:

- Every resource must have an identifiable owning project and run.
- VM definitions and writable virtual disks must be stored in project-specific locations.
- Container writable storage and volumes must be associated with their project and run.
- Temporary execution files must be stored in designated temporary directories.
- Resource metadata must identify the underlying infrastructure resource, such as a libvirt domain UUID or container ID.
- Resources must be removed when their lifecycle ends, unless the professor explicitly requests preservation for debugging or inspection.
- Interrupted executions must leave enough metadata for subsequent cleanup.

A provider must not assume that deleting a project directory automatically removes external infrastructure resources. It must first destroy or unregister those resources safely.

### 4.6. Shared platform assets and caches

Some assets can be reused across multiple projects.

Examples include:

- Base virtual machine images.
- Immutable operating system images.
- Container images.
- Downloaded package caches.
- Native test module caches.

Duplicating these assets inside every project can consume unnecessary disk space.

Thot may therefore maintain a shared user-owned cache outside project directories.

A possible arrangement is:

```text
~/.cache/thot/
├── images/
│   ├── alpine/
│   └── debian/
├── containers/
└── modules/
```

Shared assets must be clearly distinguished from project-specific runtime resources.

The cache must support safe reuse, versioning and cleanup. A resource must not be deleted while a project or active execution still depends on it.

The professor should be able to inspect cache usage and remove unused resources through an explicit cleanup operation.

### 4.7. Conceptual directory structure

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
    │   ├── definition/
    │   ├── instance/
    │   ├── students/
    │   ├── logs/
    │   ├── reports/
    │   ├── grades/
    │   └── runtime/
    │       ├── platforms/
    │       ├── temporary/
    │       └── manifests/
    │
    └── run-002/
        └── ...
```

This structure is conceptual. The actual implementation can evolve its directory layout while preserving the separation of responsibilities.

In particular:

- `definition/` contains the reusable assessment definition, including tests and assessment rules.
- `instances/` contains group-specific configurations.
- `deliveries/` contains the physical files currently available to tests.
- `runs/` contains independent historical executions, including snapshots, results and project-specific execution artifacts.

The delivery directory can be populated progressively during execution and cleaned up when files are no longer needed.

The exact division of configuration files between `project.yaml`, `definition/` and each instance directory can evolve without changing the conceptual model.

### 4.8. Reuse, backup and portability

The separation of project data allows professors to operate on different parts of an assessment independently.

| Required operation | Relevant project information |
|---|---|
| Reuse an assessment in another academic year | Assessment definition |
| Apply the same assessment to another class | Assessment definition plus a new instance |
| Change the participating students | Assessment instance |
| Change expected submissions or their sources | Assessment instance |
| Acquire submissions when needed | Tests and delivery references |
| Review a previous assessment | Corresponding run |
| Archive a completed assessment | Run, snapshots, evidence and preserved delivery inputs where required |
| Remove all project-specific execution resources | Project runtime directories and resource manifests |
| Backup the complete activity | Entire project directory |
| Reuse tests and evaluation criteria | Assessment definition |

A project can therefore be maintained as a reusable assessment definition, with multiple group-specific instances and independent assessment runs.

Care must be taken when archiving only part of a project: a run must retain or reference all required configuration snapshots, delivery identities and evidence to remain independently meaningful. Since the run does not copy deliverables, preserving the original files is necessary if the professor expects to reproduce the execution later.

Shared caches are not normally part of a project backup. They can be regenerated or downloaded again when necessary.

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
11. Resource cleanup and engine termination.

These phases are logically distinct but need not be executed as completely separate stages. Deliverable acquisition and release are integrated into the test dependency workflow.

### 5.1. Operation launch

The professor starts an assessment through the CLI or GUI.

The frontend validates the basic request and launches the engine with the required project, instance and execution parameters.

The engine receives the project location and operation configuration, initializes its execution context and validates the project before creating a run.

The engine runs as the professor's user whenever possible.

The launcher supervises the process and receives progress information and its final status.

### 5.2. Project validation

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
- Availability of required host tools and permissions.
- Availability of sufficient resources for the configured execution.

Validation should detect configuration errors before execution whenever possible.

It should not require that every external deliverable has already been downloaded. The availability of a file can be determined at execution time by the appropriate acquisition test.

### 5.3. Assessment initialization

The engine creates a new assessment run.

The run receives a unique identifier and records the relevant configuration versions.

The engine creates:

- A snapshot of the assessment definition.
- A copy of the selected assessment instance, including its student roster and delivery references.
- The initial student expedients.
- The initial execution state.
- The designated runtime directories.
- The initial resource manifest.

The run records the identity of the project, definition and instance from which it was created.

### 5.4. Test planning and requirement evaluation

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

### 5.5. Deliverable acquisition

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

### 5.6. Test execution

Once its requirements are satisfied, a test can execute.

Tests are executed sequentially for each student when their dependencies require it.

Different students can be processed concurrently, subject to configurable resource and parallelism limits.

The engine selects an appropriate sandbox platform and requests an execution environment from its provider.

The provider creates the required resources in the project's runtime directory, using userspace mechanisms wherever possible.

Once the environment is available, the platform agent inside the sandbox establishes communication with the engine.

The engine sends execution requests and the required test modules and inputs to the agent.

The agent executes the tests and returns their observations and artifacts.

The engine records the identity of the deliverables used by each test and persists progress incrementally.

### 5.7. Deliverable release and cleanup

When a deliverable is no longer needed, a release or cleanup test can remove it from the delivery directory.

The engine must know whether other active tests or runs still depend on the same file before allowing it to be removed.

This is particularly important when:

- Multiple tests for one student use the same file.
- Multiple students or runs share a deliverable.
- Different assessment instances reference the same physical file.
- Tests execute concurrently.

The engine should coordinate file access and release using a suitable locking, reference-counting or lease mechanism.

Cleanup should also be attempted when a run is interrupted or fails. Any files that cannot be removed must be recorded so that the professor can inspect or clean them later.

### 5.8. Assessment calculation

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

### 5.9. Evidence and report generation

The engine stores the observations, evidence and assessment results.

It can generate basic execution reports containing:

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

More advanced reports and statistics can be generated later by independent Thot tools, without requiring the engine to remain active.

### 5.10. Resource cleanup and engine termination

Before terminating, the engine must release resources associated with the completed operation.

This includes:

- Stopping and removing disposable virtual machines.
- Stopping and removing disposable containers.
- Removing project-specific temporary files.
- Closing communication channels.
- Releasing locks and leases.
- Removing temporary runtime sockets and metadata.
- Recording resources that could not be removed.

Resources intentionally preserved for debugging or inspection must be explicitly configured and recorded.

The engine persists the final run state and terminates.

The launcher receives the final status and presents the result to the professor.

### 5.11. Execution sequence

```mermaid
sequenceDiagram
    actor Professor
    participant UI as CLI / Web GUI
    participant Launcher
    participant Engine as Thot Engine
    participant Project as Project Directory
    participant Test as Test Executor
    participant Source as External Source
    participant Provider as Platform Provider
    participant Helper as Host Helper
    participant Agent as Sandbox Agent
    participant Guest as Sandbox Environment
    participant Assessment as Assessment Components

    Professor->>UI: Start assessment
    UI->>Launcher: Request operation
    Launcher->>Engine: Launch engine process
    Engine->>Project: Read definition and selected instance
    Engine->>Project: Create run and snapshot configuration
    Project-->>Engine: Run ID
    Engine-->>Launcher: Run started
    Launcher-->>UI: Display progress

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
            Provider->>Helper: Request privileged operation if required
            Helper-->>Provider: Operation result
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

        Engine->>Assessment: Evaluate observations and applicability
        Assessment-->>Engine: Checks, marks, rubrics and grades
        Engine->>Project: Persist student expedient
    end

    Engine->>Project: Generate reports and finalize run
    Engine->>Project: Clean project-specific runtime resources
    Engine-->>Launcher: Assessment completed
    Launcher-->>UI: Display final status
    UI-->>Professor: Show results
    Engine->>Engine: Exit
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

### 6.3. Parallelism and resource management

The engine supports concurrent assessment of different students, subject to configurable limits.

Within an individual student assessment, tests normally execute sequentially according to their dependencies.

This allows Thot to balance execution time against the available CPU, memory, storage and virtualization resources.

Parallelism should be managed centrally by the engine rather than independently by each platform agent.

The engine should consider resource requirements when scheduling work. For example, starting several virtual machines simultaneously may exceed available memory even when CPU usage is acceptable.

Resource limits should be configurable at different levels:

- Overall assessment run.
- Number of concurrent students.
- Individual test execution.
- Individual virtual machine or container.
- Disk usage and temporary storage.

The default settings should be conservative and suitable for a professor's workstation.

The engine should avoid creating unnecessary virtual machines or containers and should destroy them as soon as their results have been collected.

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
- Infrastructure resource identities.
- Assessment results.
- Cleanup operations and failures.

Where possible, recovery should resume from the last consistent execution state rather than restarting the entire assessment.

The engine must also reconcile the recorded deliverable and infrastructure state with the actual filesystem and host resources after an interruption.

For example:

- A file recorded as available may have been removed or become inaccessible.
- A virtual machine may still exist even though the engine that created it has terminated unexpectedly.
- A container may remain after an interrupted run.
- A temporary lock may no longer have an active owner.

The engine or a dedicated cleanup tool must be able to identify and reconcile these situations.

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

### 6.7. Process supervision and cancellation

The launcher supervises the engine process.

It should support:

- Receiving progress information.
- Requesting graceful cancellation.
- Detecting unexpected engine termination.
- Reporting the final exit status.
- Avoiding orphaned child processes.
- Allowing a long-running operation to continue when explicitly detached.

Cancellation should be cooperative whenever possible.

The engine should stop scheduling new tests, allow active operations to terminate safely, persist the current state and perform cleanup.

If graceful termination is not possible, the next execution or cleanup operation must be able to identify resources left behind.

The engine must not assume that the frontend remains alive for the entire duration of an assessment.

### 6.8. Cleanup and resource reconciliation

Cleanup is an explicit architectural responsibility.

Thot must be able to identify resources it owns and determine whether they are still required.

Every project-specific infrastructure resource should have an associated manifest or equivalent metadata containing:

- Project and run identifiers.
- Resource type.
- Platform provider.
- Resource identifier in the underlying infrastructure.
- Resource storage location.
- Creation time.
- Current lifecycle state.
- Cleanup status.

This information allows the engine and independent cleanup tools to locate resources even if the original process has terminated.

A cleanup operation should be able to:

1. Inspect project resource manifests.
2. Check whether the associated resources still exist.
3. Determine whether they are owned by an active execution.
4. Stop and remove stale resources.
5. Record resources that cannot be removed.
6. Report remaining disk usage and other residual resources.

Cleanup must be conservative. It must never remove shared base images, resources belonging to another project or resources whose ownership cannot be established.

## 7. Security and isolation

Thot executes programs that may contain student-controlled code. Security is therefore a fundamental architectural concern.

The architecture distinguishes between:

- The trusted professor host.
- The professor's user session.
- The Thot frontend and launcher.
- The unprivileged Thot engine.
- Host-side infrastructure providers and helpers.
- Trusted test operations that require access to host resources.
- The sandbox environment.
- The privileged platform agent inside the sandbox.
- Potentially untrusted test executables and student code.

```mermaid
flowchart TB
    subgraph HOST["Professor host"]
        subgraph USER["Professor's user context"]
            FRONTEND[CLI / GUI]
            ENGINE["Thot engine<br/>Unprivileged process"]
            PROJECT[Project storage]
            PROVIDER[Platform providers]
            TRUSTED["Trusted acquisition operations"]
        end

        subgraph PRIVILEGED["Restricted host operations"]
            HELPER["Privileged helper, if required"]
            INFRA["Host infrastructure"]
        end

        CREDS[External source credentials]
    end

    subgraph SANDBOX["Disposable sandbox - isolated"]
        AGENT["Thot platform agent<br/>Privileged inside sandbox"]
        INPUT[Student submission]
        TEST["Test executables<br/>Untrusted / restricted"]
        OUTPUT[Generated artifacts]

        AGENT --> TEST
        INPUT --> TEST
        TEST --> OUTPUT
    end

    FRONTEND --> ENGINE
    ENGINE <--> PROJECT
    ENGINE <--> PROVIDER
    ENGINE <--> TRUSTED

    TRUSTED --> CREDS
    TRUSTED --> PROJECT

    PROVIDER --> HELPER
    HELPER --> INFRA
    INFRA --> SANDBOX

    AGENT <-->|Authenticated remote channel| ENGINE
    PROJECT -->|Controlled input transfer| AGENT
    OUTPUT --> AGENT
    AGENT -->|Results and artifacts| ENGINE
```

The following security principles apply:

- Student programs should not execute directly on the professor's host by default.
- Sandbox environments should be disposable.
- The engine should run as an ordinary user, not root.
- Host infrastructure operations should use userspace mechanisms whenever possible.
- Privileged operations should be delegated to restricted helpers.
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
- Project-specific resources must be stored in project-controlled locations.
- Cleanup operations must verify resource ownership before deleting anything.

### 7.1. Privileged host operations

The engine must not run as root merely to manage virtual machines or containers.

The preferred order of implementation is:

1. Use normal userspace mechanisms where possible.
2. Use restricted permissions or user-scoped infrastructure interfaces when appropriate.
3. Delegate specific operations to a narrowly scoped privileged helper when necessary.

A privileged helper must not expose arbitrary command execution or unrestricted filesystem access.

It should provide a small set of explicit operations, such as creating, starting, stopping and destroying a particular type of virtual machine or container.

It must validate all arguments and restrict resource locations, networking, device access and other sensitive parameters.

The helper must not accept arbitrary scripts, executable paths or commands supplied by the engine or student-controlled configuration.

### 7.2. Trusted acquisition operations

Acquisition tests that access external services must not expose credentials to untrusted test code.

They should run in a trusted context with restricted permissions and controlled access to the delivery directory.

The acquisition process must not give student code unrestricted access to the professor's files, credentials or external accounts.

### 7.3. Sandbox agent and test isolation

The platform agent is a privileged component inside the sandbox and therefore represents an important security boundary.

The agent should have sufficient privileges to prepare its own execution environment and control test execution, but student code and test programs should run with the minimum privileges necessary.

The agent must not expose host credentials, unrestricted host filesystem access or infrastructure management capabilities to executed tests.

### 7.4. Local execution platform

The `local` platform is an explicit exception to the normal isolation model.

Its use should be limited to tests considered safe for host execution or to environments where the host is already appropriately isolated.

It must not become a general mechanism for executing untrusted student code directly on the professor's computer.

## 8. Infrastructure and virtualization integration

Some assessment activities require managing external infrastructure rather than simply executing a test executable.

A relevant example is the evaluation of student-submitted virtual machines.

In this scenario, Thot needs to import, start, inspect and remove virtual machines using a virtualization provider.

The engine delegates these operations to the corresponding platform provider.

The provider manages infrastructure resources and ensures that project-specific artifacts are stored in the project's designated runtime directories.

### 8.1. Host infrastructure helpers

Some infrastructure operations may require privileges beyond those of the professor's user account.

These operations are delegated to a restricted helper or infrastructure manager.

A helper can be implemented as:

- A small executable invoked through a controlled privilege mechanism.
- A user-scoped infrastructure process.
- A systemd socket-activated service.
- A dedicated host-side agent, if more complex lifecycle management becomes necessary.

A permanently running privileged service is not required by the normal local execution model.

The helper should expose a limited set of operations rather than arbitrary system commands.

The engine and platform providers remain responsible for assessment orchestration and infrastructure lifecycle decisions. The helper performs only the requested low-level host operation.

### 8.2. VirtualBox integration

The current VirtualBox integration uses a separate VirtualBox infrastructure agent to perform VirtualBox-specific operations on the host.

This infrastructure integration is distinct from the sandbox platform agents used for test execution.

The distinction is important:

- **Host infrastructure helpers or agents** perform host-side infrastructure operations, such as managing VirtualBox virtual machines.
- **Platform agents** operate inside execution environments and coordinate the execution of tests.

The VirtualBox infrastructure agent can be adapted to the on-demand process model. It does not need to be permanently running if its operations can be invoked when required by the engine.

The following diagram illustrates the distinction:

```mermaid
flowchart TB
    FRONTEND[thot CLI / GUI]
    ENGINE[On-demand Thot engine]

    PROVIDER[VirtualBox platform provider]
    VBOX[VirtualBox infrastructure helper]
    HOST[VirtualBox host]

    KVM[Libvirt / KVM provider]
    GUEST[Disposable KVM guest]
    AGENT[Thot platform agent]
    TESTS[Test executables]

    PROJECT[Project runtime storage]

    FRONTEND --> ENGINE
    ENGINE --> PROVIDER
    PROVIDER --> VBOX
    VBOX --> HOST

    ENGINE --> KVM
    KVM --> GUEST
    GUEST --> AGENT
    AGENT <-->|Authenticated communication| ENGINE
    AGENT --> TESTS

    ENGINE --> PROJECT
    PROVIDER --> PROJECT
```

The VirtualBox helper manages external VM infrastructure, whereas the KVM platform agent runs inside the guest and controls test execution.

These responsibilities should remain conceptually separate.

For example, the current OVA screening workflow checks whether a submitted virtual machine can be imported, started, stopped and removed.

A successful VM start does not establish that its operating system booted successfully. Further tests must independently verify the services and behavior required by the assessment.

### 8.3. Userspace virtualization and containers

Providers should prefer userspace virtualization and container mechanisms.

Examples include:

- User-scoped libvirt connections where their capabilities are sufficient.
- Rootless Podman or Docker configurations.
- User-owned VM definitions and virtual disk storage.
- Project-specific container volumes and writable layers.

Access to system-level virtualization services or rootful container daemons must be treated as privileged access.

A process running as an ordinary user but belonging to a group that can control a rootful Docker daemon is not meaningfully restricted from host-level operations.

### 8.4. Project-local infrastructure storage

All disposable virtual machines, containers, virtual disks, snapshots and other project-specific resources must be created in designated project directories.

Providers should not rely on default global storage locations when a project-specific location can be configured.

For example, a KVM provider should configure its virtual machine storage and definitions to use the current run's runtime directory.

A container provider should use project-specific writable storage and volumes. Where the container runtime maintains additional internal metadata outside the project, Thot must record the resource identifiers and ensure that the resources are removed when the run finishes.

Shared immutable base images can be stored in a user-owned cache and reused across projects.

### 8.5. Infrastructure resource lifecycle

Infrastructure providers must manage the complete lifecycle of resources they create.

This includes:

- Creation.
- Configuration.
- Startup.
- Monitoring.
- Shutdown.
- Destruction.
- Verification of cleanup.

The provider must record resource identifiers and storage locations in the run's resource manifest.

If the engine terminates unexpectedly, a later cleanup operation must be able to identify and remove stale resources.

A provider must never remove a resource merely because it has a familiar name or is located in a common storage directory. It must establish ownership using recorded identifiers and metadata.

## 9. Deployment architecture

### 9.1. On-demand execution model

Thot is designed to run on a professor's computer and is not intended to require a permanently running engine service.

The CLI and GUI act as frontends and launch the tools required by each operation.

The assessment engine is a normal process started when an assessment begins. It performs the assessment in the background, persists its execution state and terminates when the operation finishes.

Other tools operate independently on the project directory and do not require the engine to be running.

The deployment model is therefore based on on-demand processes rather than a permanently running `thotd` service.

```mermaid
flowchart TB
    PROFESSOR[Professor]

    subgraph FRONTEND["Frontend - professor's user"]
        CLI[thot CLI]
        GUI[Web GUI]
        LAUNCHER[Operation launcher]
    end

    subgraph TOOLS["Independent tools"]
        VALIDATE[Validator]
        REPORTS[Report generator]
        STATS[Statistics and analysis]
        INSPECT[Project inspector]
    end

    subgraph EXECUTION["On-demand assessment execution"]
        ENGINE["Thot engine process<br/>Unprivileged"]
        PROVIDERS[Platform providers]
        PROJECT[Project directory]
    end

    subgraph HOST["Host infrastructure"]
        HELPER["Restricted host helper<br/>Only when required"]
        INFRA["KVM / libvirt / Docker / VirtualBox"]
    end

    subgraph SANDBOX["Disposable execution environments"]
        AGENT[Thot platform agent]
        TESTS[Test executables]
    end

    PROFESSOR --> CLI
    PROFESSOR --> GUI

    CLI --> LAUNCHER
    GUI --> LAUNCHER

    CLI --> VALIDATE
    CLI --> REPORTS
    CLI --> STATS
    CLI --> INSPECT

    VALIDATE <--> PROJECT
    REPORTS <--> PROJECT
    STATS <--> PROJECT
    INSPECT <--> PROJECT

    LAUNCHER --> ENGINE
    ENGINE <--> PROJECT
    ENGINE <--> PROVIDERS

    PROVIDERS --> HELPER
    HELPER --> INFRA
    INFRA --> SANDBOX

    ENGINE <-->|Remote communication| AGENT
    AGENT --> TESTS
```

The diagram represents logical responsibilities, not necessarily separate operating-system processes.

The CLI, launcher, engine and platform providers can share Rust libraries. The engine is a separate process during assessment execution, but it does not need to expose a permanent service.

The host helper is only started or contacted when an operation requires it.

### 9.2. CLI deployment

The CLI is the primary frontend and launcher.

For a normal assessment operation, the process hierarchy can be:

```text
Professor's shell
└── thot run
    └── Thot engine
        ├── Platform provider
        ├── Test execution
        └── Sandbox communication
```

The CLI starts the engine as a child process, forwards progress information and collects its exit status.

The engine runs with the professor's user identity unless a specific operation requires a restricted helper.

The CLI should not implement assessment logic or directly execute infrastructure operations.

Independent CLI commands can invoke their corresponding tools or shared Rust libraries without launching the engine.

### 9.3. GUI deployment

The Web GUI is intended to provide an alternative frontend for the same operations.

For local use, the GUI can be served by a lightweight local backend.

When the professor starts an assessment, the backend launches the engine process and supervises it.

The backend can communicate with the engine through a local HTTP API, Unix socket or another suitable local mechanism.

Neither the engine nor the GUI backend needs to run permanently.

The GUI should not have direct responsibility for managing virtual machines, containers or privileged host operations. Those responsibilities remain with the engine, providers and restricted helpers.

### 9.4. Engine execution and process lifecycle

The engine is launched for a particular operation and should terminate when that operation is complete.

It must not require a permanently running daemon or a system-wide service installation.

The launcher is responsible for process supervision, while the engine is responsible for execution state and recovery.

For long-running operations, the engine can optionally be detached from the frontend. In that case, it must persist its state incrementally and provide a way for a later frontend invocation to inspect the operation.

The engine must not depend on the frontend remaining active throughout the assessment.

### 9.5. Privilege model

All normal Thot processes should run as the professor's user.

This includes:

- CLI.
- GUI backend.
- Operation launcher.
- Assessment engine.
- Independent project tools.
- Platform providers, where possible.

The preferred approach for infrastructure management is userspace execution.

If a provider requires elevated privileges, it delegates only the necessary operation to a restricted helper.

The engine must not run as root merely because one platform requires a privileged host operation.

The use of a different unprivileged engine account is not required for the initial local deployment model. It can be considered later if a stronger separation between the professor's user session and assessment execution becomes necessary.

### 9.6. Project and resource ownership

All persistent assessment information and project-specific artifacts belong to the project directory.

This includes configuration, delivery references, run results, evidence, reports, virtual machine definitions, virtual disks, container storage and other execution artifacts.

The project directory is the primary boundary for backup, portability and cleanup.

Shared immutable resources can be stored in user-owned caches outside the project, provided their ownership, reuse and cleanup are explicitly managed.

Temporary operating-system runtime resources can use standard runtime directories, but must be removed when the operation ends.

Thot should provide inspection and cleanup commands that allow professors to identify:

- Project-specific runtime resources.
- Resources belonging to completed or interrupted runs.
- Shared cache usage.
- Resources that could not be removed.
- Disk space consumed by project artifacts and shared caches.

### 9.7. Deployment scope

The primary deployment target is a professor's workstation.

The architecture can also support other deployment arrangements without changing the project model or assessment logic.

Possible future deployments include:

- **Dedicated assessment workstation:** Thot runs on a dedicated computer with more CPU, memory and storage resources.
- **Remote assessment server:** A backend runs the engine on a server that owns the project and execution infrastructure. The professor interacts through a remote GUI or CLI.
- **Virtualized host:** Thot runs inside a virtual machine or dedicated environment while platform providers manage execution environments on the underlying infrastructure, provided the required virtualization capabilities are available.

These are extensions of the local on-demand model. They do not require the normal professor-workstation deployment to operate as a permanently running service.

## 10. Current implementation and architectural evolution

The architecture described above represents the intended general design of Thot. Not every component or capability is currently implemented.

The following table summarizes the current implementation and the intended evolution towards the on-demand architecture.

| Component | Current implementation / status |
|---|---|
| Engine | Rust-based Thot engine |
| CLI | Implemented |
| HTTP API / `thotd` | Implemented; intended to evolve into an on-demand execution interface rather than a permanently running service |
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
| VirtualBox infrastructure agent | Implemented for daemon-based infrastructure operations; adaptation to on-demand execution is required |
| Project-local VM and container artifacts | Architectural requirement; provider integration and cleanup mechanisms must enforce it |
| Shared user-owned platform caches | Architectural direction |
| Privileged host helpers | Architectural direction |
| Evidence and reports | Project-based persistence and generation |
| Independent reporting and analysis tools | Architectural direction |

The implementation is evolving towards a more complete separation between the engine, execution platforms, infrastructure management and assessment logic.

The main architectural evolution goals are:

1. Make the assessment engine an independently executable, on-demand process.
2. Separate the engine's execution lifecycle from the frontend lifecycle.
3. Retain a local execution interface without requiring a permanently running HTTP service.
4. Keep project validation, reporting, statistics and inspection independent of the assessment engine.
5. Maintain a stable, platform-independent test execution contract.
6. Standardize remote communication between the engine and platform agents.
7. Keep platform agents inside their respective sandbox environments.
8. Separate host-side infrastructure lifecycle management from in-sandbox test execution.
9. Prefer userspace virtualization and container mechanisms.
10. Introduce restricted host helpers for operations that genuinely require elevated privileges.
11. Integrate deliverable acquisition and release into the test execution and dependency model.
12. Support explicit test requirements for deliverable availability and other prerequisites.
13. Coordinate deliverable access and cleanup safely across concurrent tests and runs.
14. Keep external source credentials in a trusted host-side context.
15. Expand sandbox platform support without modifying assessment logic.
16. Formalize the separation between assessment definition, instances, deliveries and runs.
17. Ensure that runs preserve sufficient configuration and delivery identity information to remain independently inspectable.
18. Store all project-specific execution artifacts in dedicated project directories.
19. Introduce explicit resource manifests and cleanup mechanisms for virtual machines, containers and other infrastructure resources.
20. Allow shared immutable platform assets to be cached in user-owned locations without duplicating them in every project.
21. Complete recovery and reconciliation mechanisms for interrupted assessments.
22. Improve resource management and configurable limits for CPU, memory, disk and parallel execution.
23. Introduce the Web GUI as a local frontend and launcher.
24. Preserve the project directory as the authoritative source of assessment information.

## 11. Summary

Thot is a modular, project-centred assessment system designed primarily to run on a professor's computer.

It is based on an **on-demand execution model**: the CLI or GUI launches the required tool, and the assessment engine runs as a normal process for the duration of an assessment. It persists execution state and results in the project directory and terminates when the operation finishes.

The engine does not need to run permanently as a background service. Other tools can inspect project data directly to generate reports, calculate statistics, analyse results or manage project information without starting the engine.

The architecture separates three fundamental processes:

1. **Information gathering:** tests execute operations against student deliverables and collect observations and evidence. They can also acquire and release deliverables as required by the assessment workflow.
2. **Assessment:** checks, marks, rubrics and grades interpret those observations and calculate evaluation results.
3. **Orchestration:** the engine coordinates test planning, deliverable availability, sandbox execution, assessment and persistence.

The delivery directory is the common storage location for files required by tests. Deliverables can be acquired lazily from external sources and removed when no longer needed. Test requirements prevent execution when required files are unavailable, while assessment rules can distinguish missing submissions from unsuccessful evaluations.

Sandbox platforms isolate test execution from the professor's host environment. Platform providers manage the lifecycle of execution environments, while platform agents run inside those environments and communicate with the engine to control test execution and return results.

Host infrastructure operations should use userspace mechanisms whenever possible. Operations requiring elevated privileges are delegated to restricted helpers rather than requiring the entire engine to run as root.

The project data model distinguishes between reusable assessment definitions, group-specific assessment instances, physical student deliveries and independent assessment runs.

This allows professors to reuse assessment definitions across groups and academic years, manage student submissions independently, and preserve historical records of every assessment execution without duplicating large deliverables in every run.

The project directory is also the primary boundary for resource ownership and cleanup. Project-specific virtual machines, containers, virtual disks, snapshots, temporary execution files and evidence are stored in dedicated project directories. Shared immutable platform assets can be maintained in user-owned caches to avoid unnecessary duplication.

Resource efficiency, userspace operation, isolation, traceability and cleanup are fundamental architectural requirements. Thot should consume only the resources needed for the current operation and leave the professor's computer in a clean, understandable state when execution finishes.

This design allows Thot to evolve by adding new interfaces, independent tools, test modules, execution platforms and assessment methods without compromising the independence of its core components.