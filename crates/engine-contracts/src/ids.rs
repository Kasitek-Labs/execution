//! Strongly typed identifiers.

use crate::errors::EngineError;
use serde::{Deserialize, Serialize};
use std::fmt;

macro_rules! id_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(
            Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, EngineError> {
                let value = value.into();
                if value.trim().is_empty() {
                    return Err(EngineError::Validation(
                        concat!(stringify!($name), " cannot be empty").into(),
                    ));
                }
                Ok(Self(value))
            }

            /// Construct an identifier without validation.
            ///
            /// Use this only for generated identifiers and deterministic tests.
            #[must_use]
            pub fn new_unchecked(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&self.0)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self::new_unchecked(value)
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self::new_unchecked(value)
            }
        }
    };
}

id_type!(
    /// Identifies one durable execution.
    ExecutionId
);
id_type!(
    /// Identifies one worker attempt at an execution.
    AttemptId
);
id_type!(
    /// Identifies a worker.
    WorkerId
);
id_type!(
    /// Stable operation key chosen by the worker.
    StepKey
);
id_type!(
    /// Identifies a persisted wait.
    WaitId
);
