# ADR 0015 · Instance-owned local deliveries

Accepted for the on-demand architecture on 2026-12-12.

## Context

Groups reuse an assessment. Students often submit files with identical names, sometimes several per student. Flattening the submission tree requires renaming files and makes it easy to select the wrong group's work.

## Decision

Each instance owns its read-only originals under `instances/<group-id>/deliveries/`. Keep the professor's directory structure. A local locator identifies a file or directory by its complete path relative to the selected source, at arbitrary depth. A student's folder name need not match their roster ID. The assignment supplies that link.

Only the instance maps logical delivery IDs to sources and locators. Assessments refer to submissions exclusively by logical ID. The same assessment works when another group uses different filenames or a different provider. See the [resolution rules](../configuration.md#instance-data-and-source-identities).

The local agent resolves the frozen assignment and publishes a verified working copy in private run staging. The guest sees only its assigned inputs. Keep observations and provenance in the run after releasing the copy. Neither release nor cleanup modifies the originals. See [ADR 0011](0011-deliverable-lifecycle-as-workflow-tests.md).

## Consequences

A group can be archived with its originals by copying its instance directory. Preserve the shared definition and project-level runs separately for assessment history. There is no project-root fallback or cross-instance lookup. Identical basenames cannot serve as keys for inventory, assignment, staging or recovery.
