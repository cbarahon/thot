# Named student resources and test parameters

**Status: implementation complete through Sprint 7; host qualification and Sprint 8 rollout remain open.** Sprints 1–2 provide joined student properties and named/list assignment resources. Sprint 3 implements typed JSONPath binding for native operation parameters; see the [parameter binding contract](../architecture/test-parameter-bindings.md). Sprint 4 adds scheme-aware locators, immutable host intake, content-addressed run pools and leases. Sprints 5–6 add an opt-in Alpine virtiofs exchange, read-only selected input projections, ABI v2 output manifests, streamed host repository ingestion, and protocol-v5 durable acknowledgement. VSOCK file staging remains for legacy mode. Output publication has no packaged producer yet. Alpine attempt reports retain only selected binding values with origins and matched input provenance. The daemon now invokes the same native run implementation as the CLI, persists run state, and exposes projected JSON results and verified artifacts. CLI reports support instructor/student/export projections. Student ZIP archives remain unavailable; the current full run archive is instructor-only. Nested-KVM qualification is pending. See the [migration design](student-inputs-virtiofs-migration.md) and [sprint tracker](student-inputs-virtiofs-sprints.md). The [local evaluation architecture](../architecture/local-evaluation.md) defines the broader execution model.

## What changes for a professor

A run builds a private record for each student from the roster and their assignments. CSV headers and assignment keys supply the names. Each test selects the values it needs, and its operation manifest supplies the expected types. A student can submit a report and a VM, publish a website and identify a GitHub account in one activity. A website-only student can run the website check even if they submitted no files.

Illustrative roster:

```csv
student_id,name,email,website_url,github_login
s01,Ada,ada@example.org,https://ada.example.org/course,ada-example
```

Illustrative assignments:

```yaml
assignments:
  - student_id: s01
    resources:
      report: final.pdf
      lab_vm: gdrive:example-file-id
```

Illustrative project fragments (operation names other than libvirt are examples):

```yaml
tests:
  - id: read-report
    builtin: pdf/check_text
    parameters: {document: $.student.report, expected: "Results"}
  - id: import-lab
    builtin: libvirt/import_ova
    parameters: {ova: $.student.lab_vm, name: course-lab}
  - id: check-site
    builtin: http/check_content
    parameters:
      url: $.student.website_url
  - id: check-author
    builtin: github/check_profile
    parameters: {account: $.student.github_login}
```

## One student object

Join the roster row and the student's reviewed assignments by stable student ID before evaluating any parameter. Both sources contribute properties directly under `$.student`. Moving `website_url` from the CSV to a named assignment keeps the same selector and URL value. Ordinary strings from either source are preserved until the consuming parameter supplies a type. A file parameter accepts a locator string or an inventory item with a locator and filename. Existing single-file `deliverable: final.pdf` is accessible as `$.student.deliverable`. Group assignments contribute properties to each member. Record the source row or assignment entry separately as run evidence.

Reserve canonical identity keys. An assignment cannot overwrite them. For other keys, an empty roster cell permits an assignment to supply the value. If two sources supply a populated value for one student and key, identify both locations during validation and ask the professor to rename or remove one. Only deliberate multi-item assignments create lists.

## Guessing names for submissions

After matching inventory items to students, `thot assignments guess` proposes keys based on the lowercase final filename extension, such as `pdf` and `ova`. Use `file` for files without a usable extension. This groups filenames for convenience; content validation still belongs to the consuming operation. Preserve provider IDs for duplicate display names. Show uncertain student matches and key collisions for review. Keep explicit names and manually supplied list order on subsequent guesses.

For example, the following is a proposed assignment for one VM and two PDFs:

```yaml
assignments:
  - student_id: s01
    resources:
      ova: lab.ova
      pdf: [appendix.pdf, final-report.pdf]
```

In the student context, inventory items expose at least `name` (original filename) and `locator` (stable provider selector where available). Guess writes names or provider selectors in the assignment file; the runner obtains the metadata from the selected inventory. The file binder accepts the selected item directly. The professor can therefore write:

| Intended input | Parameter value (JSONPath) |
|---|---|
| The VM | `$.student.ova` |
| The first PDF in the reviewed order | `$.student.pdf[0]` |
| The PDF with “report” in its filename | `$.student.pdf[?search(@.name, 'report')]` |
| All PDFs for an operation accepting a list | `$.student.pdf` |

For generated keys, use a consistent shape across the reviewed roster: if anyone has multiple PDFs, guess writes lists for everyone with PDFs, including singleton lists. When every student has at most one, the simple scalar form suffices. Sort generated lists by filename and then provider selector, and snapshot the reviewed order. An absent key gives zero matches. For a required single file, zero matches invokes the missing-input policy and multiple matches require disambiguation before grading. A professor who knows the intended roles can replace the `pdf` list with `report: final-report.pdf` and `appendix: appendix.pdf`, then use `$.student.report` throughout the project. Quote filter expressions in YAML when punctuation requires it.

Use the same JSONPath grammar as [Thot's statistics tests](../../crates/thot-test-logic/src/statistics.rs), with `$` as the document root. In the proposed schema, recognize a whole parameter string starting with `$.student` at a complete member boundary as a binding in ordinary value parameters. Parse it once and evaluate it against the current student's snapshot. Bracket notation after the namespace handles headers such as `$.student['website-url']`. Selected values are data and are never evaluated a second time. No interpolation is needed.

Preserve literal JSONPath arguments of operations such as `stats/yaml_extract`: a parameter declared as a query expression is passed through verbatim. Existing schema versions retain their literal parameter semantics. In the new schema, reserve an explicit literal form such as `{literal: "$.student.name"}` for the rare ordinary string that looks like a binding. Scalar parameters require one match; lists require a list-accepting parameter. Reject ambiguous scalar matches. Apply the operation's missing-input policy to absent values.

## Resource semantics and ownership

| Concept | Proposed responsibility |
|---|---|
| Roster attributes | Retain optional columns as strings in a namespaced map in the private student expedient. Preserve leading zeros. Preserve existing mandatory CSV identity headers and aliases, and require a unique stable student ID for sandbox joins. Reject duplicate or ambiguous headers. Empty optional cells represent absence. Only explicitly bound values reach a test. |
| Assignment | Associate named selectors with a student or existing group of students. Keep inventory, guess, review and import workflows. Guess extension-based keys from matched files and permit manual role names. Report ambiguous matches for professor review. Snapshot the selected assignment rows into each student's run context. |
| Operation manifest | Declare the expected type and cardinality once for each parameter. The engine validates the selected value and materializes it when a file is required. |
| Locator scheme | Identify how to resolve a reference. A bare assignment filename in a new project defaults to a child of the configured delivery folder, equivalent to `file:final.pdf`. An explicit `gdrive:ID` identifies a provider object. For an account use `github:account/LOGIN` or normalize a login selected for an account parameter. An HTTPS URL bound as a URL stays a value until an operation requests network access. |
| Provider | Resolve a selector under the project and administrator policy into a typed value or a particular revision of an artifact. Inventory is an optional capability for discoverable providers. File and Drive can produce the same file kind. A GitHub account, repository and repository snapshot have distinct meanings and should have distinct types. |
| Sandbox provider | Make a verified `InputLease` available for the lifetime of the consuming attempts. Sprint 4 freezes assignment deliveries and records size, digest, provider ID/revision and a deterministic directory manifest. With the opt-in Alpine virtiofs mode, Sprint 6 publishes selected leases read-only and projects current compatibility paths; the VSOCK delivery adapter remains for legacy mode. |

Use an allowlisted parser for schemes. Define escaping and structured selectors for literal filenames containing colons and for provider-specific IDs or revisions. Resolve file selectors under an approved root with traversal and symlink protection. Never infer a provider from arbitrary student text. A URL may equally identify a live endpoint or the source of a downloaded artifact. Require the project to select the intended semantics.

## Run, execution and evidence contracts

1. **Compile once.** The engine validates selector syntax, properties available across the joined roster, types, cardinality, module manifests, placement and required capabilities. Report project errors before VM provisioning. Resolve bindings without executing student-authored expressions.
2. **Join per student.** Create a versioned run snapshot containing identity, attributes, selected assignment rows and logical resource references. Keep descriptive attributes distinct from assessed submissions. A group can share a file reference while each member retains their own URL. Keep group attempts separate when their bound inputs differ.
3. **Plan per test.** Determine eligibility from that test's bindings and dependencies. A missing required student submission marks the affected test as not delivered under grading policy. Optional inputs use a declared default or absence. An invalid student value needs a distinct diagnostic. Provider outages, denied platform capabilities and authentication failures are infrastructure outcomes, never automatic student failures.
4. **Resolve and materialize on demand.** Deduplicate artifact acquisition by provider identity and revision or verified content digest. Use immutable bytes across attempts. Enforce file, size and time limits and release storage after the last consumer, including cancellation. Continue to hold OAuth credentials on the trusted acquisition side. An account login conveys identity only and grants no authentication or proof of ownership.
5. **Invoke through the native SDK.** Describe input kinds and cardinality on the operation manifest. Bind file arguments to agent-issued input handles and guest-local paths, keeping verified digest, size and role in the existing inputs context. Bind scalar resources in ordinary typed JSON parameters. Only send the projection required for that attempt. Never expose a host path or the entire expedient through the invocation. Use the same projection for supported professor-authored modules through their adapter.
6. **Record observations.** Persist per-test bindings to the run's resource IDs alongside the existing module, attempt and result evidence. For an artifact record provider, selector, resolved revision, size and digest. For a live HTTP check record requested target, observation time, final target, status and bounded evidence appropriate to the operation. For GitHub record stable account ID or commit SHA when available. Regrading captured evidence and rerunning a live check have different reproducibility guarantees. Exporters must distinguish private instructor records from student-facing or portable reports, including the original roster snapshot.

Network access is a capability of the selected operation and execution environment. An HTTP test needs an approved network policy (including redirect and resolved-address checks) or a trusted fetch operation with explicit snapshot semantics. A test of live HTTP behavior cannot silently be replaced by analysis of a downloaded body. Place live checks on a qualified executor while the OVA importer runs on its offline Alpine profile. Aggregate observations in the expedient without depending on another platform's filesystem.

## Fit with today's implementation

- The [CSV importer](../../crates/thot-engine/src/student_csv.rs), core student types and project persistence now retain optional string properties. The Alpine runner projects these into the joined per-student context alongside reviewed assignment resources.
- The [Alpine runner](../../apps/thot-alpine-poc/src/main.rs) validates assignments, binds typed parameters and uses a run-scoped input pool for selected local/Drive deliveries. With `runtime.virtiofs_enabled: true`, it prepares a per-unit input/output exchange before VM startup, negotiates protocol 5, projects selected files read-only into compatible `/work` paths, and ingests declared test outputs before acknowledging completion. Attempt evidence records only JSONPath-selected parameter values/origins and links selected file bindings to provider ID, revision, digest and size. The default remains disabled pending nested-host qualification. VSOCK file staging remains for legacy mode. URL-only scheduling uses the existing scalar path, but daemon execution does not yet support the native operation compiler.
- The [delivery crate](../../crates/thot-delivery/src/lib.rs) provides local and Drive inventory/acquisition, plus the [`ArtifactPool`](../../crates/thot-delivery/src/artifact_pool.rs), `InputLease` and scheme-aware locator resolver. Local files and directories are copied into private storage; Drive objects keep provider identity/revision. Identical content is deduplicated and leased objects are read-only until their last consumer releases them. Adding a new provider or a privileged execution capability still requires platform support.
- Put serializable declarations, references and evidence in [core](../../crates/thot-core/src/sandbox_contracts.rs), compile them in the engine, and use the same normalized plan from CLI and daemon adapters. Extend the SDK and agent protocol by negotiated version where wire data changes. Preserve native module negotiation and the distinction between input references and mutable VM handles.
- The daemon legacy run preparation uses the shared `StudentContext` join for roster and named assignment properties to validate the input merge, then discards the raw context. This prevents unused roster values from leaking through expedient/API/archive JSON; historic reports containing `instructor_evidence.student_context` remain readable. The daemon executor still runs `VMActivityProject` test references and does not compile native `SandboxProject` operations. The CLI run archive retains content-addressed artifacts and result references; explicit instructor-versus-student archive projections are still required before sharing those archives.

## Adoption and decisions before approval

Start with read compatibility. Translate old single/multiple/group assignments, name filters, ordering and per-delivery execution into explicit internal bindings. A bare name in an **existing Drive project** must still select from that project's Drive inventory. Introduce the new default-file rule under a versioned schema. Read historical expedients as recorded; avoid fabricating resource identities for old observations.

Deliver in slices: first support roster extras and resolved plans for current file tests; then add scalar bindings and URL-only execution; finally qualify additional resolvers and executors. A mixed-project acceptance run should show the PDF, VM and HTTP tests consuming distinct inputs, two tests reusing one artifact, one missing OVA leaving the HTTP test runnable, and an unavailable provider producing a pending infrastructure result. Include round trips for group assignments, old Drive projects, archives and restricted report exports.

Before finalizing the schema, settle these choices:

- **Roster retention and privacy.** Decide whether all extra columns enter portable instructor archives or only declared attributes do. The default recommendation is private retention plus explicit export selection. Check raw snapshot files as well as derived reports.
- **Lists and repetition.** Declare whether a module accepts a list or the engine runs once per element. Require explicit pairing rules for multiple lists before permitting combinations.
- **Live evidence and identity.** Decide when immutable snapshots are mandatory, what live evidence may be retained, and whether an activity needs proof that a student controls a submitted account.
- **Network placement.** Qualify an executor for controlled live requests and define which projects may reach institutional private services. This is a prerequisite for the HTTP example.
- **Author experience.** Try the syntax with a single local file, an existing Drive assignment and the mixed example. Keep the one-file workflow brief while making ambiguous sources a validation error. Choose the final field names and schema version after these trials.
