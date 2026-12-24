# ADR 0017 — Automated assessment instance preparation

**Accepted for implementation.** [Migration plan 006](../on-demand-architecture-migration/006-instance-flow-plan.md) tracks delivery. The [configuration contract](../configuration.md#automated-instance-preparation) defines the inputs.

## Context

An instructor may receive only a spreadsheet of deployed endpoints, only submissions with a roster, or a mixture. The current intake command couples roster generation to file matching. The on-demand planner accepts only one application-specific URL property. A CSV-only directory can therefore fail discovery before the professor can prepare it.

## Decision

Use **instance** for one application of a definition. Select it with `--instance` and write `instance_id` in generated v2 documents. Read legacy v1 instances, `group_id`, `--group` and saved runs during migration.

Make `thot instance prepare` the common entry point. Keep the roster, source settings, originals and explicit overrides as authored inputs. Generate a reviewable `instance.yaml`. Discover the instance before requiring its generated file. Only assessments declaring deliveries need an inventory. Reuse matching, confinement and deferred acquisition from [ADR 0004](0004-unified-delivery-intake-and-lazy-leases.md) and [ADR 0015](0015-instance-deliveries.md).

Import **every** CSV column outside the recognized identity fields into each student's properties under its exact header. No declaration, alias table or allowlist in the assessment is required. Resolve student JSONPath expressions in both workflow and evaluation data parameters against the same frozen student. The consuming parameter defines its type and constraints.

## Consequences

Changing the roster affects future runs. Saved-evidence grading uses frozen values and preserves the execution compatibility check. Keep student data separate from executable expressions, operation identities, authorization and credentials. Only pass selected values to a test. Treat the roster, generated file, backups and snapshots as private. Preserve missing evidence and infrastructure failures as distinct outcomes under [ADR 0003](0003-separate-observation-from-assessment.md).
