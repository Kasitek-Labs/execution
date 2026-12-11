//! Rust client for the execution engine HTTP API.

use hmac::{Hmac, KeyInit, Mac};
use kasitek_execution_contracts::{
    negotiate_protocol, Budget, DeployImpact, Execution, ExecutionError, ExecutionEvent,
    ExecutionId, JsonValue, Lease, ProtocolInfo, StepContract, StepKey, StepKind, StepRecord,
    SubmitExecution, SuspendOutcome, WaitId, WaitKind, WaitResolution, WorkerId, WorkloadContract,
    PROTOCOL_VERSION,
};
use reqwest::{Method, RequestBuilder};
use serde::de::DeserializeOwned;
use serde::Serialize;
use sha2::Sha256;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

/// Stable idempotency key for an external effect executed inside a step.
///
/// Derived only from the execution id and the deterministic step op id, so
/// it is identical on every resume/retry of the same step. Pass it to
/// providers that accept idempotency keys: if a worker crashes after the
/// provider applied the effect but before the step commit landed, the
/// re-execution presents the same key and the provider can dedupe instead
/// of applying the effect twice. See the engine's effect-reconciliation
/// policy in docs/operations/security.md.
#[must_use]
pub fn effect_idempotency_key(execution_id: &ExecutionId, op_id: &StepKey) -> String {
    format!("{execution_id}:{op_id}")
}

/// Client error.
#[derive(Debug, Error)]
pub enum ClientError {
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("api error {status}: {body}")]
    Api { status: u16, body: String },
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("worker signing failed")]
    Signing,
}

/// Async client for the engine server.
#[derive(Debug, Clone)]
pub struct Client {
    base_url: String,
    http: reqwest::Client,
    auth_token: Option<String>,
    tenant_id: String,
    worker_secret: Option<String>,
}

impl Client {
    #[must_use]
    pub fn new(base_url: impl Into<String>) -> Self {
        let base_url = base_url.into();
        Self {
            base_url: base_url.trim_end_matches('/').to_owned(),
            http: reqwest::Client::new(),
            auth_token: None,
            tenant_id: "default".to_owned(),
            worker_secret: None,
        }
    }

    #[must_use]
    pub fn with_auth(mut self, token: impl Into<String>, tenant: impl Into<String>) -> Self {
        self.auth_token = Some(token.into());
        self.tenant_id = tenant.into();
        self
    }

    #[must_use]
    pub fn with_worker_secret(mut self, secret: impl Into<String>) -> Self {
        self.worker_secret = Some(secret.into());
        self
    }

    /// Fetch the server's protocol advertisement (`GET /v1/protocol`).
    pub async fn protocol(&self) -> Result<ProtocolInfo, ClientError> {
        self.get_json("/v1/protocol").await
    }

    /// Register a worker, negotiating the protocol version first.
    /// Fails with a typed API error (HTTP 426) if the server cannot
    /// negotiate the requested version.
    pub async fn register_worker(
        &self,
        worker_id: &WorkerId,
        capabilities: Vec<String>,
    ) -> Result<WorkerRegistration, ClientError> {
        // Fail fast locally if this build's version is somehow unsupported.
        let _ = negotiate_protocol(Some(PROTOCOL_VERSION));
        self.post_worker(
            "/v1/worker/register",
            &RegisterWorkerBody {
                worker_id: worker_id.clone(),
                capabilities,
                protocol_version: Some(PROTOCOL_VERSION),
            },
            worker_id.as_str(),
        )
        .await
    }

    pub async fn submit(&self, command: &SubmitExecution) -> Result<Execution, ClientError> {
        self.post("/v1/executions", command).await
    }

    pub async fn get(&self, id: &ExecutionId) -> Result<Execution, ClientError> {
        self.get_json(&format!("/v1/executions/{id}")).await
    }

    pub async fn get_step(
        &self,
        id: &ExecutionId,
        key: &StepKey,
    ) -> Result<Option<StepRecord>, ClientError> {
        self.get_json(&format!("/v1/executions/{id}/steps/{key}"))
            .await
    }

    pub async fn list(&self) -> Result<Vec<Execution>, ClientError> {
        self.get_json("/v1/executions").await
    }

    pub async fn cancel(&self, id: &ExecutionId, reason: &str) -> Result<Execution, ClientError> {
        self.post(
            &format!("/v1/executions/{id}/cancel"),
            &CancelBody { reason },
        )
        .await
    }

    pub async fn pause(&self, id: &ExecutionId) -> Result<Execution, ClientError> {
        self.post(&format!("/v1/executions/{id}/pause"), &EmptyBody {})
            .await
    }

    pub async fn resume(&self, id: &ExecutionId) -> Result<Execution, ClientError> {
        self.post(&format!("/v1/executions/{id}/resume"), &EmptyBody {})
            .await
    }

    /// Operator retry of a terminally failed execution (committed steps replay).
    pub async fn retry(&self, id: &ExecutionId) -> Result<Execution, ClientError> {
        self.post(&format!("/v1/executions/{id}/retry"), &EmptyBody {})
            .await
    }

    /// Permanently purge a terminal execution and its journal.
    pub async fn purge_execution(&self, id: &ExecutionId) -> Result<(), ClientError> {
        let response = self
            .request(Method::DELETE, &format!("/v1/executions/{id}"))
            .send()
            .await?;
        let status = response.status();
        if status.is_success() {
            Ok(())
        } else {
            Err(ClientError::Api {
                status: status.as_u16(),
                body: response.text().await?,
            })
        }
    }

    pub async fn signal(
        &self,
        id: &ExecutionId,
        name: &str,
        payload: JsonValue,
    ) -> Result<Execution, ClientError> {
        self.post(
            &format!("/v1/executions/{id}/signals"),
            &SignalBody { name, payload },
        )
        .await
    }

    pub async fn events(&self, id: &ExecutionId) -> Result<Vec<ExecutionEvent>, ClientError> {
        self.events_after(id, 0).await
    }

    pub async fn events_after(
        &self,
        id: &ExecutionId,
        after: usize,
    ) -> Result<Vec<ExecutionEvent>, ClientError> {
        let response = self
            .request(
                Method::GET,
                &format!("/v1/executions/{id}/events?after={after}"),
            )
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .send()
            .await?;
        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() {
            return Err(ClientError::Api {
                status: status.as_u16(),
                body: text,
            });
        }
        let mut events = Vec::new();
        for line in text.lines() {
            if let Some(data) = line.strip_prefix("data:") {
                let data = data.trim();
                if data.is_empty() {
                    continue;
                }
                events.push(serde_json::from_str(data)?);
            }
        }
        Ok(events)
    }

    pub async fn resolve_wait(
        &self,
        id: &ExecutionId,
        wait_id: &WaitId,
        resolution: &WaitResolution,
    ) -> Result<Execution, ClientError> {
        self.post(
            &format!("/v1/executions/{id}/waits/{wait_id}/resolve"),
            resolution,
        )
        .await
    }

    pub async fn lease(
        &self,
        worker_id: &WorkerId,
        lease_ms: u64,
    ) -> Result<Option<Lease>, ClientError> {
        self.post_worker(
            "/v1/worker/lease",
            &LeaseBody {
                worker_id,
                lease_ms,
            },
            worker_id.as_str(),
        )
        .await
    }

    pub async fn heartbeat(&self, lease: &Lease, lease_ms: u64) -> Result<Lease, ClientError> {
        self.post_worker(
            "/v1/worker/heartbeat",
            &HeartbeatBody { lease, lease_ms },
            lease.worker_id.as_str(),
        )
        .await
    }

    pub async fn commit(
        &self,
        lease: &Lease,
        key: &StepKey,
        kind: &StepKind,
        input: &JsonValue,
        output: &JsonValue,
    ) -> Result<StepRecord, ClientError> {
        self.post_worker(
            "/v1/worker/steps",
            &CommitBody {
                lease,
                key,
                kind,
                input,
                output,
            },
            lease.worker_id.as_str(),
        )
        .await
    }

    pub async fn complete(
        &self,
        lease: &Lease,
        output: &JsonValue,
    ) -> Result<Execution, ClientError> {
        self.post_worker(
            "/v1/worker/complete",
            &CompleteBody { lease, output },
            lease.worker_id.as_str(),
        )
        .await
    }

    pub async fn fail(
        &self,
        lease: &Lease,
        error: &ExecutionError,
    ) -> Result<Execution, ClientError> {
        self.post_worker(
            "/v1/worker/fail",
            &FailBody { lease, error },
            lease.worker_id.as_str(),
        )
        .await
    }

    pub async fn suspend(
        &self,
        lease: &Lease,
        op_id: &StepKey,
        wait: &WaitKind,
    ) -> Result<SuspendOutcome, ClientError> {
        self.post_worker(
            "/v1/worker/suspend",
            &SuspendBody { lease, op_id, wait },
            lease.worker_id.as_str(),
        )
        .await
    }

    pub async fn tick(&self) -> Result<Vec<ExecutionEvent>, ClientError> {
        self.post("/v1/admin/tick", &EmptyBody {}).await
    }

    pub async fn reassign_version(
        &self,
        id: &ExecutionId,
        version: &str,
    ) -> Result<Execution, ClientError> {
        self.post(
            &format!("/v1/executions/{id}/reassign"),
            &ReassignBody { version },
        )
        .await
    }

    pub async fn register_contract(
        &self,
        name: &str,
        version: &str,
        compatible_with: &[String],
        steps: &[StepContract],
    ) -> Result<WorkloadContract, ClientError> {
        self.post(
            &format!("/v1/workloads/{name}/versions/{version}/contract"),
            &ContractBody {
                compatible_with,
                steps,
            },
        )
        .await
    }

    pub async fn get_contract(
        &self,
        name: &str,
        version: &str,
    ) -> Result<Option<WorkloadContract>, ClientError> {
        self.get_json(&format!("/v1/workloads/{name}/versions/{version}/contract"))
            .await
    }

    pub async fn deploy_impact(
        &self,
        name: &str,
        from: &str,
        to: &str,
    ) -> Result<DeployImpact, ClientError> {
        self.get_json(&format!("/v1/workloads/{name}/impact?from={from}&to={to}"))
            .await
    }

    pub async fn submit_child(
        &self,
        parent: &ExecutionId,
        command: &SubmitExecution,
    ) -> Result<Execution, ClientError> {
        self.post(&format!("/v1/executions/{parent}/children"), command)
            .await
    }

    pub async fn children(&self, parent: &ExecutionId) -> Result<Vec<Execution>, ClientError> {
        self.get_json(&format!("/v1/executions/{parent}/children"))
            .await
    }

    pub async fn submit_child_reserved(
        &self,
        parent: &ExecutionId,
        command: &SubmitExecution,
        budget: &Budget,
    ) -> Result<Execution, ClientError> {
        self.post(
            &format!("/v1/executions/{parent}/children/reserved"),
            &ReservedChildBody { command, budget },
        )
        .await
    }

    pub async fn set_budget(
        &self,
        id: &ExecutionId,
        budget: &Budget,
    ) -> Result<Execution, ClientError> {
        self.post(&format!("/v1/executions/{id}/budget"), budget)
            .await
    }

    pub async fn get_state(
        &self,
        id: &ExecutionId,
    ) -> Result<std::collections::BTreeMap<String, JsonValue>, ClientError> {
        self.get_json(&format!("/v1/executions/{id}/state")).await
    }

    pub async fn set_state(
        &self,
        lease: &Lease,
        key: &str,
        value: &JsonValue,
    ) -> Result<Execution, ClientError> {
        self.post_worker(
            "/v1/worker/state",
            &StateBody { lease, key, value },
            lease.worker_id.as_str(),
        )
        .await
    }

    pub async fn delete_state(&self, lease: &Lease, key: &str) -> Result<Execution, ClientError> {
        self.post_worker(
            "/v1/worker/state/delete",
            &StateDeleteBody { lease, key },
            lease.worker_id.as_str(),
        )
        .await
    }

    pub async fn charge(
        &self,
        lease: &Lease,
        tokens: u64,
        cost_micros: u64,
    ) -> Result<Execution, ClientError> {
        self.post_worker(
            "/v1/worker/usage",
            &UsageBody {
                lease,
                tokens,
                cost_micros,
            },
            lease.worker_id.as_str(),
        )
        .await
    }

    pub async fn purge(&self, before: u64) -> Result<serde_json::Value, ClientError> {
        self.post("/v1/admin/purge", &PurgeBody { before }).await
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        let mut request = self
            .http
            .request(method, format!("{}{}", self.base_url, path))
            .header("x-tenant-id", &self.tenant_id);
        if let Some(token) = &self.auth_token {
            request = request.bearer_auth(token);
        }
        request
    }

    async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, ClientError> {
        let response = self.request(Method::GET, path).send().await?;
        self.parse(response).await
    }

    async fn post_worker<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
        worker_id: &str,
    ) -> Result<T, ClientError> {
        let mut request = self.request(Method::POST, path).json(body);
        if let Some(secret) = self.worker_secret.as_deref() {
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |duration| duration.as_millis());
            let timestamp = u64::try_from(timestamp).unwrap_or(u64::MAX);
            let canonical = format!("{timestamp}\nPOST\n{path}\n{worker_id}");
            let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())
                .map_err(|_| ClientError::Signing)?;
            mac.update(canonical.as_bytes());
            let signature = hex::encode(mac.finalize().into_bytes());
            request = request
                .header("x-worker-id", worker_id)
                .header("x-worker-timestamp", timestamp.to_string())
                .header("x-worker-signature", signature);
        }
        let response = request.send().await?;
        self.parse(response).await
    }

    async fn post<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, ClientError> {
        let response = self.request(Method::POST, path).json(body).send().await?;
        self.parse(response).await
    }

    async fn parse<T: DeserializeOwned>(
        &self,
        response: reqwest::Response,
    ) -> Result<T, ClientError> {
        let status = response.status();
        if !status.is_success() {
            return Err(ClientError::Api {
                status: status.as_u16(),
                body: response.text().await?,
            });
        }
        Ok(response.json().await?)
    }
}

#[derive(Debug, Serialize)]
struct RegisterWorkerBody {
    worker_id: WorkerId,
    capabilities: Vec<String>,
    protocol_version: Option<u32>,
}

/// Successful worker registration: the negotiated protocol version.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct WorkerRegistration {
    pub protocol_version: u32,
    pub worker_id: WorkerId,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Serialize)]
struct CancelBody<'a> {
    reason: &'a str,
}

#[derive(Debug, Serialize)]
struct EmptyBody {}

#[derive(Debug, Serialize)]
struct SignalBody<'a> {
    name: &'a str,
    payload: JsonValue,
}

#[derive(Debug, Serialize)]
struct LeaseBody<'a> {
    worker_id: &'a WorkerId,
    lease_ms: u64,
}

#[derive(Debug, Serialize)]
struct HeartbeatBody<'a> {
    lease: &'a Lease,
    lease_ms: u64,
}

#[derive(Debug, Serialize)]
struct CommitBody<'a> {
    lease: &'a Lease,
    key: &'a StepKey,
    kind: &'a StepKind,
    input: &'a JsonValue,
    output: &'a JsonValue,
}

#[derive(Debug, Serialize)]
struct CompleteBody<'a> {
    lease: &'a Lease,
    output: &'a JsonValue,
}

#[derive(Debug, Serialize)]
struct FailBody<'a> {
    lease: &'a Lease,
    error: &'a ExecutionError,
}

#[derive(Debug, Serialize)]
struct SuspendBody<'a> {
    lease: &'a Lease,
    op_id: &'a StepKey,
    wait: &'a WaitKind,
}

#[derive(Debug, Serialize)]
struct ReassignBody<'a> {
    version: &'a str,
}

#[derive(Debug, Serialize)]
struct ContractBody<'a> {
    compatible_with: &'a [String],
    steps: &'a [StepContract],
}

#[derive(Debug, Serialize)]
struct ReservedChildBody<'a> {
    command: &'a SubmitExecution,
    budget: &'a Budget,
}

#[derive(Debug, Serialize)]
struct StateBody<'a> {
    lease: &'a Lease,
    key: &'a str,
    value: &'a JsonValue,
}

#[derive(Debug, Serialize)]
struct StateDeleteBody<'a> {
    lease: &'a Lease,
    key: &'a str,
}

#[derive(Debug, Serialize)]
struct UsageBody<'a> {
    lease: &'a Lease,
    tokens: u64,
    cost_micros: u64,
}

#[derive(Debug, Serialize)]
struct PurgeBody {
    before: u64,
}

#[cfg(test)]
mod effect_key_tests {
    use super::*;

    #[test]
    fn effect_key_is_stable_and_step_scoped() {
        let execution = ExecutionId::from("exec-1");
        let op = StepKey::from("tool:charge");
        assert_eq!(
            effect_idempotency_key(&execution, &op),
            "exec-1:tool:charge"
        );
        assert_eq!(
            effect_idempotency_key(&execution, &op),
            effect_idempotency_key(&execution, &op)
        );
        assert_ne!(
            effect_idempotency_key(&execution, &op),
            effect_idempotency_key(&execution, &StepKey::from("tool:refund"))
        );
    }
}
