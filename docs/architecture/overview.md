# Architecture

Thot lets a professor describe an assessment as a project, supply a roster and
student submissions, run tests, and review evidence and marks. Projects and
results are persisted so that assessments can be inspected later. Tests produce
observations; checks and rubrics interpret those observations. Infrastructure
failures require attention and must not silently become student marks.

## Components

```mermaid
flowchart LR
 P[Professor] --> CLI[thot CLI]
 CLI --> Project[Project configuration, roster and assignments]
 CLI --> Intake[Local folder or Google Drive delivery agent]
 CLI --> Local[KVM Alpine runner]
 CLI --> API[thotd HTTP API]
 API --> Engine[Assessment engine]
 Engine --> VBox[VirtualBox agent]
 VBox --> Host[VirtualBox host]
 Local --> Libvirt[Host libvirt and QEMU/KVM]
 Libvirt --> Alpine[Disposable Alpine guest]
 Alpine --> Agent[Alpine agent]
 Agent --> Modules[Native test modules or instructor programs]
 Local --> Results[Run journal, artifacts and reports]
 Engine --> Results
 Intake --> Local
 Intake --> Engine
```

The local runner uses a prepared Alpine baseline and creates a disposable clone
for each student. The Alpine agent receives execution requests and runs test
programs in that guest. Native modules are installed with the release, pinned by
manifest and digest, and transferred to the guest. The daemon path coordinates
assessments through its HTTP API and delegates VirtualBox operations to a
separate agent. These are separate providers with different capabilities.

Project files contain the sandbox configuration, ordered tests, evaluation
rules, roster and assignment mapping. A delivery agent obtains submissions from
a local folder or Google Drive. The host retains Drive credentials. For the
Alpine path, input acquisition creates a private snapshot. The default transport
stages files over VSOCK; an opt-in virtiofs mode exports a read-only input share
and a separate writable output directory. VSOCK carries control and module
traffic. The writable share uses the host filesystem directly and does not
enforce a disk quota while a test is running.

## Local evaluation

```mermaid
sequenceDiagram
 actor Professor
 participant CLI as thot CLI and worker
 participant Source as Delivery source
 participant KVM as libvirt/KVM
 participant Guest as Alpine agent and tests
 participant Store as Run store
 Professor->>CLI: thot run
 CLI->>Store: Snapshot project and create run
 CLI-->>Professor: Run ID
 CLI->>KVM: Prepare or reuse Alpine baseline
 loop Each student
   CLI->>Source: Acquire assigned input
   CLI->>KVM: Start disposable guest and attach inputs
   CLI->>Guest: Send module and execute ordered tests
   Guest-->>CLI: Observations and output
   CLI->>Store: Record evidence and assessment
   CLI->>KVM: Remove student guest and exchange
 end
 Professor->>CLI: thot status / log / report
 CLI->>Store: Read progress and results
```

The current OVA screening example checks import, start, stop and removal. A
running VM does not establish that its operating system booted successfully.
A clean installation of release 0.1.58 completed the first two students of a
three-student local OVA run. Google Drive, memory headroom, recovery and other
release qualification remain open; see [status](../status.md).
