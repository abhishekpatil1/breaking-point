//! Human-readable duration serialization and deserialization (`5s`, `200ms`, etc.).

use std::fmt;
use std::time::Duration;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Wrapper around [`Duration`] that serializes/deserializes using `humantime` strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DurationSpec(pub Duration);

impl DurationSpec {
    /// Returns the underlying standard library [`Duration`].
    #[must_use]
    pub const fn as_std(&self) -> Duration {
        self.0
    }
}

impl From<DurationSpec> for Duration {
    fn from(value: DurationSpec) -> Self {
        value.0
    }
}

impl From<Duration> for DurationSpec {
    fn from(value: Duration) -> Self {
        Self(value)
    }
}

impl Serialize for DurationSpec {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&humantime::format_duration(self.0).to_string())
    }
}

impl<'de> Deserialize<'de> for DurationSpec {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct DurationVisitor;

        impl<'de> Visitor<'de> for DurationVisitor {
            type Value = DurationSpec;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a humantime duration string (e.g. '5s', '200ms') or non-negative integer seconds")
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                let trimmed = v.trim();
                humantime::parse_duration(trimmed)
                    .map(DurationSpec)
                    .map_err(|err| de::Error::custom(format!("invalid duration '{v}': {err}")))
            }

            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                if v < 0 {
                    return Err(de::Error::custom(format!(
                        "duration seconds must be non-negative, got {v}"
                    )));
                }
                Ok(DurationSpec(Duration::from_secs(v as u64)))
            }

            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(DurationSpec(Duration::from_secs(v)))
            }
        }

        deserializer.deserialize_any(DurationVisitor)
    }
}
