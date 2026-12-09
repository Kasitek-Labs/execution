//! Workload contracts and deploy-impact analysis.
//!
//! A workload version declares the step keys and kinds it can replay. The engine
//! compares a live execution's committed journal against a target version's
//! contract. This is a structural dry run, not execution of new code.

use crate::execution::{ExecutionStatus, StepKind};
use crate::ids::{ExecutionId, StepKey};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// One step a workload version can replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepContract {
    pub key: StepKey,
    pub kind: StepKind,
}

/// The step surface of one workload version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkloadContract {
    pub workload: String,
    pub version: String,
    #[serde(default)]
    pub compatible_with: Vec<String>,
    #[serde(default)]
    pub steps: Vec<StepContract>,
    /// Allow step keys to be generated dynamically (for agent runs).
    #[serde(default)]
    pub dynamic_keys: bool,
    /// Step kinds accepted when `dynamic_keys` is true.
    #[serde(default)]
    pub allowed_kinds: Vec<StepKind>,
}

impl WorkloadContract {
    pub fn new(
        workload: impl Into<String>,
        version: impl Into<String>,
        steps: Vec<StepContract>,
    ) -> Result<Self, crate::errors::EngineError> {
        let workload = workload.into();
        let version = version.into();
        if workload.trim().is_empty() {
            return Err(crate::errors::EngineError::Validation(
                "workload cannot be empty".into(),
            ));
        }
        if version.trim().is_empty() {
            return Err(crate::errors::EngineError::Validation(
                "workload version cannot be empty".into(),
            ));
        }
        let mut seen = BTreeSet::new();
        for step in &steps {
            if !seen.insert(step.key.clone()) {
                return Err(crate::errors::EngineError::Validation(format!(
                    "duplicate step contract {}",
                    step.key
                )));
            }
        }
        Ok(Self {
            workload,
            version,
            compatible_with: Vec::new(),
            steps,
            dynamic_keys: false,
            allowed_kinds: Vec::new(),
        })
    }

    #[must_use]
    pub fn is_compatible_with(&self, version: &str) -> bool {
        self.compatible_with.iter().any(|value| value == version)
    }
}

/// One live execution's structural shadow-replay result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImpactExecution {
    pub execution_id: ExecutionId,
    pub status: ExecutionStatus,
    pub committed_steps: usize,
    pub missing_steps: Vec<StepKey>,
    pub changed_steps: Vec<StepKey>,
}

impl ImpactExecution {
    #[must_use]
    pub fn is_breaking(&self) -> bool {
        !self.missing_steps.is_empty() || !self.changed_steps.is_empty()
    }
}

/// The deploy-impact report for one workload version transition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeployImpact {
    pub workload: String,
    pub from_version: String,
    pub to_version: String,
    pub target_contract_found: bool,
    pub breaking: Vec<ImpactExecution>,
    pub safe: Vec<ImpactExecution>,
}
