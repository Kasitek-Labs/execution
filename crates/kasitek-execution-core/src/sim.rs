//! Deterministic simulation helpers.
//!
//! Tests use this harness to advance logical time, crash workers, and replay
//! committed steps without a database or network.

use crate::clock::{Clock, ManualClock};
use crate::engine::Engine;
use crate::store::InMemoryStore;
use kasitek_execution_contracts::{
    Execution, ExecutionError, ExecutionEvent, ExecutionId, JsonValue, Lease, RetryPolicy, StepKey,
    StepKind, StepRecord, SubmitExecution, SuspendOutcome, Timestamp, WaitId, WaitKind,
    WaitResolution, WorkerId, WorkloadRef,
};
use serde_json::json;

/// Default lease used by the simulation harness.
pub const DEFAULT_LEASE_MS: u64 = 30_000;

/// A deterministic engine harness.
pub struct Sim {
    pub engine: Engine<InMemoryStore>,
    pub clock: ManualClock,
    pub worker: WorkerId,
}

impl Sim {
    #[must_use]
    pub fn new() -> Self {
        Self::with_clock(Timestamp::from_millis(1_000))
    }

    #[must_use]
    pub fn with_clock(start: Timestamp) -> Self {
        let clock = ManualClock::new(start);
        let engine = Engine::new(InMemoryStore::new(), Box::new(clock.clone()));
        Self {
            engine,
            clock,
            worker: WorkerId::from("worker-1"),
        }
    }

    pub async fn submit(&mut self, id: &str, workload: &str, input: JsonValue) -> Execution {
        self.submit_with_key(id, workload, input, None).await
    }

    pub async fn submit_with_key(
        &mut self,
        id: &str,
        workload: &str,
        input: JsonValue,
        idempotency_key: Option<&str>,
    ) -> Execution {
        self.engine
            .submit(SubmitExecution {
                execution_id: ExecutionId::from(id),
                workload: WorkloadRef::new(workload, "v1").expect("valid workload"),
                input,
                idempotency_key: idempotency_key.map(str::to_owned),
                retry_policy: RetryPolicy::default(),
                budget: kasitek_execution_contracts::Budget::default(),
            })
            .await
            .expect("submit")
    }

    pub async fn lease(&mut self) -> Lease {
        self.engine
            .lease(self.worker.clone(), DEFAULT_LEASE_MS)
            .await
            .expect("lease")
            .expect("ready execution")
    }

    pub async fn try_lease(&mut self) -> Option<Lease> {
        self.engine
            .lease(self.worker.clone(), DEFAULT_LEASE_MS)
            .await
            .expect("lease")
    }

    pub async fn commit(&mut self, lease: &Lease, key: &str, output: JsonValue) -> StepRecord {
        self.engine
            .commit_step(
                lease,
                StepKey::from(key),
                StepKind::from("task"),
                json!({ "key": key }),
                output,
            )
            .await
            .expect("commit step")
    }

    pub async fn complete(&mut self, lease: &Lease, output: JsonValue) -> Execution {
        self.engine.complete(lease, output).await.expect("complete")
    }

    pub async fn fail(&mut self, lease: &Lease, error: ExecutionError) -> Execution {
        self.engine.fail(lease, error).await.expect("fail")
    }

    pub async fn suspend(&mut self, lease: &Lease, key: &str, kind: WaitKind) -> SuspendOutcome {
        self.engine
            .suspend(lease, StepKey::from(key), kind)
            .await
            .expect("suspend")
    }

    pub async fn resolve(
        &mut self,
        id: &ExecutionId,
        wait_id: &WaitId,
        resolution: WaitResolution,
    ) -> Execution {
        self.engine
            .resolve_wait(id, wait_id, resolution)
            .await
            .expect("resolve wait")
    }

    pub async fn signal(&mut self, id: &ExecutionId, name: &str, payload: JsonValue) -> Execution {
        self.engine.signal(id, name, payload).await.expect("signal")
    }

    pub async fn cancel(&mut self, id: &ExecutionId) -> Execution {
        self.engine
            .cancel(id, "cancelled by test")
            .await
            .expect("cancel")
    }

    pub async fn tick(&mut self) -> Vec<ExecutionEvent> {
        self.engine.tick().await.expect("tick")
    }

    pub async fn events(&mut self) -> Vec<ExecutionEvent> {
        self.engine.take_events()
    }

    pub async fn get(&self, id: &ExecutionId) -> Execution {
        self.engine.get(id).await.expect("execution")
    }

    pub async fn get_step(&self, id: &ExecutionId, key: &str) -> Option<StepRecord> {
        self.engine
            .get_step(id, &StepKey::from(key))
            .await
            .expect("get step")
    }

    /// Advance past the lease and let the engine expire the attempt.
    pub async fn crash_worker(&mut self) {
        self.clock.advance(DEFAULT_LEASE_MS + 1);
        self.tick().await;
    }

    pub fn now(&self) -> Timestamp {
        self.clock.now()
    }
}

impl Default for Sim {
    fn default() -> Self {
        Self::new()
    }
}
