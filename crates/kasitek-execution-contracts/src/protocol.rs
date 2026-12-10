//! Worker/engine protocol versioning and negotiation.
//!
//! The protocol version is negotiated at worker registration
//! (`POST /v1/worker/register`) and discoverable via `GET /v1/protocol`.
//! Policy: within a version, protocol changes are additive only (new
//! optional fields/endpoints). Removing or renaming fields, or changing
//! semantics, requires a new protocol version. Clients that omit a version
//! are treated as the current version (legacy behaviour); servers in this
//! build support exactly the current version, so older versions are only
//! accepted once a successor exists (then the minimum is raised).

use crate::errors::EngineError;
use serde::{Deserialize, Serialize};

/// Current (and only) supported worker protocol version.
pub const PROTOCOL_VERSION: u32 = 1;

/// Oldest protocol version this build will negotiate with.
pub const MIN_SUPPORTED_PROTOCOL_VERSION: u32 = 1;

/// Server protocol advertisement (`GET /v1/protocol`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtocolInfo {
    pub supported_versions: Vec<u32>,
    pub preferred_version: u32,
    pub minimum_supported_version: u32,
}

impl ProtocolInfo {
    #[must_use]
    pub fn current() -> Self {
        Self {
            supported_versions: vec![PROTOCOL_VERSION],
            preferred_version: PROTOCOL_VERSION,
            minimum_supported_version: MIN_SUPPORTED_PROTOCOL_VERSION,
        }
    }
}

/// Negotiate a client-requested protocol version against this build.
///
/// `None` means the client did not declare a version (legacy clients) and
/// is treated as the current version.
pub fn negotiate_protocol(requested: Option<u32>) -> Result<u32, EngineError> {
    match requested {
        None => Ok(PROTOCOL_VERSION),
        Some(version) if (MIN_SUPPORTED_PROTOCOL_VERSION..=PROTOCOL_VERSION).contains(&version) => {
            Ok(version)
        }
        Some(version) => Err(EngineError::ProtocolMismatch(format!(
            "unsupported protocol version {version} (supported: {MIN_SUPPORTED_PROTOCOL_VERSION}..={PROTOCOL_VERSION})"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_version_means_current() {
        assert_eq!(negotiate_protocol(None), Ok(PROTOCOL_VERSION));
    }

    #[test]
    fn current_version_negotiates() {
        assert_eq!(negotiate_protocol(Some(PROTOCOL_VERSION)), Ok(1));
    }

    #[test]
    fn future_version_is_rejected() {
        assert!(matches!(
            negotiate_protocol(Some(PROTOCOL_VERSION + 1)),
            Err(EngineError::ProtocolMismatch(_))
        ));
    }
}
