//! Raw TOML deserialization types for measurement specs.
//!
//! `[http]` is deserialized directly via a custom visitor rather than through an intermediate
//! `toml::Value` so TOML line/column spans and exact field errors are preserved while still
//! rejecting the legacy `http = "https://..."` string form with a clear upgrade message.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::Value as Json;

use crate::{Lifetime, Method, Output};

/// The spec file as written in TOML. Unknown fields are refused by the parser.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Raw {
    pub(crate) spec: u32,
    pub(crate) measurement: String,
    pub(crate) command: Option<Vec<String>>,
    pub(crate) timeout: String,
    pub(crate) repeat: u32,
    #[serde(default)]
    pub(crate) warmup: u32,
    pub(crate) group: Option<String>,
    pub(crate) http: Option<RawHttpField>,
    pub(crate) service: Option<RawService>,
    #[serde(default)]
    pub(crate) prediction: Vec<RawPrediction>,
    pub(crate) copies: Option<i64>,
    #[serde(default)]
    pub(crate) output: Output,
    #[serde(default)]
    pub(crate) observe: Vec<RawObserve>,
    #[serde(default)]
    pub(crate) conditions: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) grid: BTreeMap<String, Vec<toml::Value>>,
    pub(crate) setup: Option<Vec<String>>,
    pub(crate) prepare: Option<Vec<String>>,
    pub(crate) cleanup: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) env: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) cell: Vec<RawCell>,
    pub(crate) order: Option<RawOrder>,
    pub(crate) seed: Option<u64>,
    #[serde(default)]
    pub(crate) conditions_from: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub(crate) digests: BTreeMap<String, String>,
}

/// Accepts either the `[http]` table (deserialized directly to preserve TOML spans) or the
/// retired `http = "http://..."` string form (so validation can emit the migration message).
pub(crate) enum RawHttpField {
    Table(RawHttp),
    LegacyString(String),
}

impl<'de> Deserialize<'de> for RawHttpField {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct HttpFieldVisitor;

        impl<'de> Visitor<'de> for HttpFieldVisitor {
            type Value = RawHttpField;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an [http] table")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(RawHttpField::LegacyString(value.to_string()))
            }

            fn visit_string<E>(self, value: String) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(RawHttpField::LegacyString(value))
            }

            fn visit_map<A>(self, map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                RawHttp::deserialize(de::value::MapAccessDeserializer::new(map))
                    .map(RawHttpField::Table)
            }
        }

        deserializer.deserialize_any(HttpFieldVisitor)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawCell {
    pub(crate) name: String,
    pub(crate) command: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) env: BTreeMap<String, String>,
    pub(crate) prepare: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) conditions: BTreeMap<String, String>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RawOrder {
    Cells,
    Interleaved,
    Shuffled,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawService {
    pub(crate) command: Vec<String>,
    pub(crate) ready: String,
    pub(crate) ready_timeout: String,
    #[serde(default)]
    pub(crate) lifetime: Lifetime,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawHttp {
    pub(crate) url: String,
    #[serde(default)]
    pub(crate) method: Method,
    pub(crate) body: Option<String>,
    pub(crate) body_file: Option<String>,
    pub(crate) content_type: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawPrediction {
    pub(crate) name: String,
    pub(crate) of: String,
    pub(crate) command: Vec<String>,
    pub(crate) value: String,
    pub(crate) unit: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawObserve {
    pub(crate) name: String,
    pub(crate) pointer: String,
    #[serde(default)]
    pub(crate) kind: RawKind,
    pub(crate) unit: Option<String>,
    pub(crate) better: Option<RawBetter>,
    pub(crate) equals: Option<Json>,
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RawKind {
    #[default]
    Number,
    Flag,
    Text,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RawBetter {
    Lower,
    Higher,
    None,
}
