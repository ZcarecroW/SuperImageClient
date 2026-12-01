//! Identifiers.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

/// An id the Supermachine API hands out (models, images, batches, folders …).
///
/// The API sends strings (`"pw77ym1w11a78vp"`) although its documentation shows numbers, so both
/// are accepted when reading. `null` reads as the empty id.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct RemoteId(pub String);

impl RemoteId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Display for RemoteId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for RemoteId {
    fn from(id: &str) -> Self {
        Self(id.to_owned())
    }
}

impl From<String> for RemoteId {
    fn from(id: String) -> Self {
        Self(id)
    }
}

impl<'de> Deserialize<'de> for RemoteId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        Ok(RemoteId(match value {
            serde_json::Value::String(text) => text,
            serde_json::Value::Number(number) => number.to_string(),
            serde_json::Value::Null => String::new(),
            other => other.to_string(),
        }))
    }
}

/// Reads an optional remote id where the API may send `null`, a number, a string or nothing.
pub fn optional_remote_id<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<RemoteId>, D::Error> {
    let id = RemoteId::deserialize(deserializer)?;
    Ok(if id.is_empty() || id.0 == "0" { None } else { Some(id) })
}

/// A row in the local library.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ImageId(pub i64);

impl fmt::Display for ImageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// A job in the queue.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct JobId(pub u64);

impl fmt::Display for JobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_ids_read_from_strings_numbers_and_null() {
        let ids: Vec<RemoteId> = serde_json::from_str(r#"["abc", 12345, null]"#).unwrap();
        assert_eq!(ids, vec![RemoteId::from("abc"), RemoteId::from("12345"), RemoteId::default()]);
    }
}
