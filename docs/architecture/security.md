# Security and resource isolation

> Status: proposed v0.1. Validate against implementation as it evolves.

Authenticate clients and workers, scope identities to allowed workloads and authorize status, signals and cancellation. Use authenticated transport across trust boundaries and avoid recording unnecessary secrets. Limit payload sizes, queue growth, active attempts and retry rates.

The engine coordinates arbitrary workloads but does not sandbox their application code automatically. Worker isolation is a deployment responsibility unless an explicit sandbox is implemented. Test forged attempt tokens, cross-tenant queries, replayed commands, malicious payloads, overload and stale-worker results.

Research secrets handling, audit trails and workload fairness. Publish the threat model and documented limits instead of claiming absolute isolation.

[Documentation index](../README.md)
