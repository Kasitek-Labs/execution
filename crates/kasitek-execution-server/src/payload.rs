//! Tenant payload protection: PII redaction and optional AES-GCM encryption.
//!
//! The engine stores opaque JSON. The server applies redaction to every ingress
//! payload and, when a tenant key is configured, encrypts journal payloads
//! before they reach the store. Reads decrypt at the API boundary.

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use kasitek_execution_contracts::{
    EngineError, Execution, JsonValue, Wait, WaitKind, WaitResolution,
};
use regex::Regex;
use serde_json::{json, Map};

const ENVELOPE_VERSION: &str = "v1";
const DEFAULT_PATTERNS: &[&str] = &[
    r"(?i)bearer\s+[a-z0-9._\-]{8,}",
    r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}",
    r"(?i)(api[_-]?key|secret|token)\s*[:=]\s*[A-Za-z0-9._\-]{8,}",
];

/// Payload redaction and optional envelope encryption.
#[derive(Clone)]
pub struct PayloadCodec {
    key: Option<[u8; 32]>,
    redactions: Vec<Regex>,
}

impl std::fmt::Debug for PayloadCodec {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PayloadCodec")
            .field("encrypted", &self.key.is_some())
            .field("redactions", &self.redactions.len())
            .finish()
    }
}

impl Default for PayloadCodec {
    fn default() -> Self {
        Self {
            key: None,
            redactions: DEFAULT_PATTERNS
                .iter()
                .filter_map(|pattern| Regex::new(pattern).ok())
                .collect(),
        }
    }
}

impl PayloadCodec {
    pub fn new(key_hex: Option<&str>, patterns: &[String]) -> Result<Self, EngineError> {
        let key = match key_hex {
            Some(value) if !value.trim().is_empty() => {
                let bytes = hex::decode(value.trim()).map_err(|error| {
                    EngineError::Validation(format!("invalid tenant key hex: {error}"))
                })?;
                let bytes: [u8; 32] = bytes.try_into().map_err(|_| {
                    EngineError::Validation("tenant key must be 32 bytes (64 hex chars)".into())
                })?;
                Some(bytes)
            }
            _ => None,
        };
        let mut redactions = Vec::new();
        for pattern in DEFAULT_PATTERNS {
            redactions.push(Regex::new(pattern).map_err(|error| {
                EngineError::Validation(format!("invalid default redaction pattern: {error}"))
            })?);
        }
        for pattern in patterns {
            if pattern.trim().is_empty() {
                continue;
            }
            redactions.push(Regex::new(pattern).map_err(|error| {
                EngineError::Validation(format!("invalid redaction pattern: {error}"))
            })?);
        }
        Ok(Self { key, redactions })
    }

    #[must_use]
    pub fn encrypted(&self) -> bool {
        self.key.is_some()
    }

    /// Redact strings and, when configured, encrypt the whole JSON value.
    pub fn protect(&self, value: JsonValue) -> Result<JsonValue, EngineError> {
        let redacted = self.redact(value);
        if self.key.is_none() || is_envelope(&redacted) {
            return Ok(redacted);
        }
        self.encrypt(redacted)
    }

    /// Decrypt an envelope, leaving ordinary values untouched.
    pub fn reveal(&self, value: JsonValue) -> Result<JsonValue, EngineError> {
        if !is_envelope(&value) {
            return Ok(value);
        }
        let Some(key) = self.key else {
            return Ok(value);
        };
        let object = value
            .as_object()
            .ok_or_else(|| EngineError::Store("encrypted payload is not an object".into()))?;
        let nonce = object
            .get("nonce")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| EngineError::Store("encrypted payload missing nonce".into()))?;
        let ciphertext = object
            .get("ciphertext")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| EngineError::Store("encrypted payload missing ciphertext".into()))?;
        let nonce_bytes = STANDARD
            .decode(nonce)
            .map_err(|error| EngineError::Store(error.to_string()))?;
        let ciphertext = STANDARD
            .decode(ciphertext)
            .map_err(|error| EngineError::Store(error.to_string()))?;
        let cipher = Aes256Gcm::new_from_slice(&key)
            .map_err(|error| EngineError::Store(error.to_string()))?;
        let plaintext = cipher
            .decrypt(Nonce::from_slice(&nonce_bytes), ciphertext.as_ref())
            .map_err(|_| EngineError::Store("payload decryption failed".into()))?;
        serde_json::from_slice(&plaintext).map_err(|error| EngineError::Store(error.to_string()))
    }

    /// Redact strings without encrypting. Used for root input and user text.
    #[must_use]
    pub fn redact(&self, value: JsonValue) -> JsonValue {
        match value {
            JsonValue::String(text) => {
                let mut redacted = text;
                for pattern in &self.redactions {
                    redacted = pattern.replace_all(&redacted, "[REDACTED]").into_owned();
                }
                JsonValue::String(redacted)
            }
            JsonValue::Array(items) => {
                JsonValue::Array(items.into_iter().map(|item| self.redact(item)).collect())
            }
            JsonValue::Object(object) => JsonValue::Object(
                object
                    .into_iter()
                    .map(|(key, value)| (key, self.redact(value)))
                    .collect::<Map<_, _>>(),
            ),
            other => other,
        }
    }

    pub fn protect_execution(&self, execution: &mut Execution) -> Result<(), EngineError> {
        execution.input = self.redact(execution.input.clone());
        for step in execution.steps.values_mut() {
            step.input = self.protect(step.input.clone())?;
            step.output = self.protect(step.output.clone())?;
        }
        if let Some(result) = execution.result.take() {
            execution.result = Some(self.protect(result)?);
        }
        for value in execution.state.values_mut() {
            *value = self.protect(value.clone())?;
        }
        if let Some(wait) = &mut execution.wait {
            self.protect_wait(wait)?;
        }
        Ok(())
    }

    pub fn reveal_execution(&self, execution: &mut Execution) -> Result<(), EngineError> {
        for step in execution.steps.values_mut() {
            step.input = self.reveal(step.input.clone())?;
            step.output = self.reveal(step.output.clone())?;
        }
        if let Some(result) = execution.result.take() {
            execution.result = Some(self.reveal(result)?);
        }
        for value in execution.state.values_mut() {
            *value = self.reveal(value.clone())?;
        }
        if let Some(wait) = &mut execution.wait {
            self.reveal_wait(wait)?;
        }
        Ok(())
    }

    pub fn protect_wait(&self, wait: &mut Wait) -> Result<(), EngineError> {
        if let WaitKind::Approval { request, .. } = &mut wait.kind {
            *request = self.protect(request.clone())?;
        }
        Ok(())
    }

    pub fn reveal_wait(&self, wait: &mut Wait) -> Result<(), EngineError> {
        if let WaitKind::Approval { request, .. } = &mut wait.kind {
            *request = self.reveal(request.clone())?;
        }
        Ok(())
    }

    pub fn protect_resolution(
        &self,
        resolution: WaitResolution,
    ) -> Result<WaitResolution, EngineError> {
        Ok(match resolution {
            WaitResolution::Approved { data } => WaitResolution::Approved {
                data: self.protect(data)?,
            },
            WaitResolution::Denied { reason } => WaitResolution::Denied {
                reason: self
                    .redact(JsonValue::String(reason))
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            },
            WaitResolution::Signal { name, payload } => WaitResolution::Signal {
                name,
                payload: self.protect(payload)?,
            },
            WaitResolution::TimerFired { at } => WaitResolution::TimerFired { at },
            WaitResolution::ChildCompleted { result } => WaitResolution::ChildCompleted {
                result: self.protect(result)?,
            },
        })
    }

    fn encrypt(&self, value: JsonValue) -> Result<JsonValue, EngineError> {
        let Some(key) = self.key else {
            return Ok(value);
        };
        let plaintext =
            serde_json::to_vec(&value).map_err(|error| EngineError::Store(error.to_string()))?;
        let cipher = Aes256Gcm::new_from_slice(&key)
            .map_err(|error| EngineError::Store(error.to_string()))?;
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let ciphertext = cipher
            .encrypt(&nonce, plaintext.as_ref())
            .map_err(|_| EngineError::Store("payload encryption failed".into()))?;
        Ok(json!({
            "$encrypted": ENVELOPE_VERSION,
            "nonce": STANDARD.encode(nonce),
            "ciphertext": STANDARD.encode(ciphertext),
        }))
    }
}

fn is_envelope(value: &JsonValue) -> bool {
    value
        .as_object()
        .and_then(|object| object.get("$encrypted"))
        .and_then(JsonValue::as_str)
        == Some(ENVELOPE_VERSION)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypts_and_redacts_payloads() {
        let key = "11".repeat(32);
        let codec = PayloadCodec::new(Some(&key), &[]).expect("codec");
        let protected = codec
            .protect(json!({ "email": "person@example.com", "value": 7 }))
            .expect("protect");
        assert_eq!(protected["$encrypted"], "v1");
        assert!(protected.get("ciphertext").is_some());
        let revealed = codec.reveal(protected).expect("reveal");
        assert_eq!(revealed["email"], "[REDACTED]");
        assert_eq!(revealed["value"], 7);
    }

    #[test]
    fn plain_codec_redacts_without_encrypting() {
        let codec = PayloadCodec::default();
        let protected = codec
            .protect(json!({ "token": "bearer abcdefghijklmnop" }))
            .expect("protect");
        assert!(protected.get("$encrypted").is_none());
        assert_eq!(protected["token"], "[REDACTED]");
    }
}
