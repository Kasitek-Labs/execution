//! Tenant payload protection: PII redaction and optional AES-GCM encryption.
//!
//! The engine stores opaque JSON. The server applies redaction to every ingress
//! payload and, when a tenant key is configured, encrypts journal payloads
//! before they reach the store. Reads decrypt at the API boundary.

use aes_gcm::aead::{Aead, Generate, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use kasitek_execution_contracts::{
    EngineError, Execution, JsonValue, Wait, WaitKind, WaitResolution,
};
use regex::Regex;
use serde_json::{json, Map};

const ENVELOPE_VERSION_V1: &str = "v1";
const ENVELOPE_VERSION_V2: &str = "v2";
/// Key id used for envelopes written before keyrings existed.
const LEGACY_KID: &str = "legacy";
const DEFAULT_PATTERNS: &[&str] = &[
    r"(?i)bearer\s+[a-z0-9._\-]{8,}",
    r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}",
    r"(?i)(api[_-]?key|secret|token)\s*[:=]\s*[A-Za-z0-9._\-]{8,}",
];

/// Payload redaction and optional envelope encryption.
///
/// Keys live in a small keyring keyed by kid. New writes use the active
/// kid and the v2 envelope (`{"$encrypted":"v2","kid":...,...}`); legacy
/// v1 envelopes (no kid) decrypt with the `legacy` key, or the sole key
/// when the ring has exactly one entry. Rotation: deploy with
/// old+new keys (old active), then switch the active kid, then remove
/// the old key once no legacy envelopes remain.
#[derive(Clone)]
pub struct PayloadCodec {
    keys: std::collections::BTreeMap<String, [u8; 32]>,
    active_kid: Option<String>,
    redactions: Vec<Regex>,
}

impl std::fmt::Debug for PayloadCodec {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PayloadCodec")
            .field("encrypted", &self.active_kid.is_some())
            .field("active_kid", &self.active_kid)
            .field("key_count", &self.keys.len())
            .field("redactions", &self.redactions.len())
            .finish()
    }
}

impl Default for PayloadCodec {
    fn default() -> Self {
        Self {
            keys: std::collections::BTreeMap::new(),
            active_kid: None,
            redactions: DEFAULT_PATTERNS
                .iter()
                .filter_map(|pattern| Regex::new(pattern).ok())
                .collect(),
        }
    }
}

impl PayloadCodec {
    fn decode_key(kid: &str, value: &str) -> Result<[u8; 32], EngineError> {
        let bytes = hex::decode(value.trim()).map_err(|error| {
            EngineError::Validation(format!("invalid tenant key hex for {kid}: {error}"))
        })?;
        bytes.try_into().map_err(|_| {
            EngineError::Validation(format!("tenant key {kid} must be 32 bytes (64 hex chars)"))
        })
    }

    fn validate_kid(kid: &str) -> Result<(), EngineError> {
        if kid.is_empty()
            || !kid
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(EngineError::Validation(format!(
                "invalid payload key id {kid:?} (use [A-Za-z0-9_-]+)"
            )));
        }
        Ok(())
    }

    /// Build a codec from a `kid:hex,kid:hex` keyring spec.
    ///
    /// `active_kid` selects the encrypting key; it must be present in the
    /// spec. When omitted, a single-entry ring uses that entry, otherwise
    /// the caller must name the active kid explicitly.
    pub fn with_keyring(
        spec: &str,
        active_kid: Option<&str>,
        patterns: &[String],
    ) -> Result<Self, EngineError> {
        let mut keys = std::collections::BTreeMap::new();
        for entry in spec.split(',') {
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            let (kid, hex_key) = entry.split_once(':').ok_or_else(|| {
                EngineError::Validation(format!("payload keyring entry {entry:?} must be kid:hex"))
            })?;
            let kid = kid.trim();
            Self::validate_kid(kid)?;
            if keys
                .insert(kid.to_owned(), Self::decode_key(kid, hex_key)?)
                .is_some()
            {
                return Err(EngineError::Validation(format!(
                    "duplicate payload key id {kid}"
                )));
            }
        }
        if keys.is_empty() {
            return Err(EngineError::Validation(
                "payload keyring spec contains no keys".into(),
            ));
        }
        let active = match active_kid {
            Some(kid) => {
                if !keys.contains_key(kid) {
                    return Err(EngineError::Validation(format!(
                        "active payload key id {kid} not in keyring"
                    )));
                }
                kid.to_owned()
            }
            None if keys.len() == 1 => keys.keys().next().expect("one key").clone(),
            None => {
                return Err(EngineError::Validation(
                    "payload keyring with multiple keys requires an active key id".into(),
                ));
            }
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
        Ok(Self {
            keys,
            active_kid: Some(active),
            redactions,
        })
    }

    pub fn new(key_hex: Option<&str>, patterns: &[String]) -> Result<Self, EngineError> {
        let key = match key_hex {
            Some(value) if !value.trim().is_empty() => Some(Self::decode_key(LEGACY_KID, value)?),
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
        let mut keys = std::collections::BTreeMap::new();
        let active_kid = key.map(|bytes| {
            keys.insert(LEGACY_KID.to_owned(), bytes);
            LEGACY_KID.to_owned()
        });
        Ok(Self {
            keys,
            active_kid,
            redactions,
        })
    }

    #[must_use]
    pub fn encrypted(&self) -> bool {
        self.active_kid.is_some()
    }

    /// Redact strings and, when configured, encrypt the whole JSON value.
    pub fn protect(&self, value: JsonValue) -> Result<JsonValue, EngineError> {
        let redacted = self.redact(value);
        if self.active_kid.is_none() || is_envelope(&redacted) {
            return Ok(redacted);
        }
        self.encrypt(redacted)
    }

    /// Decrypt an envelope, leaving ordinary values untouched.
    pub fn reveal(&self, value: JsonValue) -> Result<JsonValue, EngineError> {
        if !is_envelope(&value) {
            return Ok(value);
        }
        let object_for_kid = value
            .as_object()
            .ok_or_else(|| EngineError::Store("encrypted payload is not an object".into()))?;
        let kid = object_for_kid.get("kid").and_then(JsonValue::as_str);
        let key = match kid {
            Some(kid) => self
                .keys
                .get(kid)
                .ok_or_else(|| EngineError::Store(format!("unknown payload key id {kid}")))?,
            None => self
                .keys
                .get(LEGACY_KID)
                .or_else(|| {
                    if self.keys.len() == 1 {
                        self.keys.values().next()
                    } else {
                        None
                    }
                })
                .ok_or_else(|| {
                    EngineError::Store("no key available to decrypt legacy payload".into())
                })?,
        };
        let object = object_for_kid;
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
        let cipher = Aes256Gcm::new_from_slice(key)
            .map_err(|error| EngineError::Store(error.to_string()))?;
        let nonce = Nonce::try_from(nonce_bytes.as_slice())
            .map_err(|error| EngineError::Store(error.to_string()))?;
        let plaintext = cipher
            .decrypt(&nonce, ciphertext.as_ref())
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
        let Some(active_kid) = self.active_kid.as_deref() else {
            return Ok(value);
        };
        let key = self
            .keys
            .get(active_kid)
            .ok_or_else(|| EngineError::Store("active payload key missing".into()))?;
        let plaintext =
            serde_json::to_vec(&value).map_err(|error| EngineError::Store(error.to_string()))?;
        let cipher = Aes256Gcm::new_from_slice(key)
            .map_err(|error| EngineError::Store(error.to_string()))?;
        let nonce = Nonce::generate();
        let ciphertext = cipher
            .encrypt(&nonce, plaintext.as_ref())
            .map_err(|_| EngineError::Store("payload encryption failed".into()))?;
        Ok(json!({
            "$encrypted": ENVELOPE_VERSION_V2,
            "kid": active_kid,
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
        == Some(ENVELOPE_VERSION_V1)
        || value
            .as_object()
            .and_then(|object| object.get("$encrypted"))
            .and_then(JsonValue::as_str)
            == Some(ENVELOPE_VERSION_V2)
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
        assert_eq!(protected["$encrypted"], "v2");
        assert_eq!(protected["kid"], "legacy");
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

    #[test]
    fn keyring_rotation_keeps_old_payloads_readable() {
        let old_key = "11".repeat(32);
        let new_key = "22".repeat(32);
        let old_codec = PayloadCodec::new(Some(&old_key), &[]).expect("old codec");
        let legacy_envelope = old_codec
            .protect(json!({ "secret": "rotate-me" }))
            .expect("protect legacy");

        // Rotated codec: both keys present, new key active.
        let spec = format!("legacy:{old_key},k2:{new_key}");
        let rotated = PayloadCodec::with_keyring(&spec, Some("k2"), &[]).expect("rotated codec");
        let revealed = rotated.reveal(legacy_envelope).expect("reveal legacy");
        assert_eq!(revealed["secret"], "rotate-me");

        let new_envelope = rotated
            .protect(json!({ "secret": "fresh" }))
            .expect("protect new");
        assert_eq!(new_envelope["$encrypted"], "v2");
        assert_eq!(new_envelope["kid"], "k2");
        assert_eq!(
            rotated.reveal(new_envelope.clone()).expect("reveal new")["secret"],
            "fresh"
        );

        // Unknown kid fails rather than guessing a key.
        let mut tampered = new_envelope;
        tampered["kid"] = json!("nope");
        assert!(rotated.reveal(tampered).is_err());
    }
}
