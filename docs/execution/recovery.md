# Crash recovery

> Status: proposed v0.1. Validate against implementation as it evolves.

If a worker dies after making an external effect but before reporting the result, the engine can reassign the logical operation once the old attempt is no longer valid. Fence stale attempts and retain the same logical operation identity. Retry external effects only under an explicit idempotency or reconciliation contract.

A provider that supports idempotency may return the prior outcome. If it does not, the system may have an uncertain outcome requiring application reconciliation. Do not promise exactly-once side effects.

## Failure experiments
Kill the worker before and after its effect and before and after result commit. Restart the engine, interrupt storage, partition a worker and submit late results. Assert no committed progress disappears, stale results cannot win and retry limits are respected. Define the failure model for disk loss, replication and disaster recovery separately.

## Diagram

![Crash recovery](../diagrams/09-recovery.svg)

[Editable Mermaid source](../diagrams/09-recovery.mmd) · [Documentation index](../README.md)
