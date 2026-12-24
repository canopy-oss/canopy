//! JSON-compatible CRDT values and conversions to and from [`loro::LoroValue`].

use std::collections::{BTreeMap, HashMap};

use loro::{LoroListValue, LoroMapValue, LoroValue};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};

/// JSON-compatible CRDT leaf or collection value stored in LiveObject containers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LiveValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    List(Vec<LiveValue>),
    Map(BTreeMap<String, LiveValue>),
}

impl From<bool> for LiveValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<i64> for LiveValue {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<i32> for LiveValue {
    fn from(value: i32) -> Self {
        Self::Int(i64::from(value))
    }
}

impl From<f64> for LiveValue {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

impl From<String> for LiveValue {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<&str> for LiveValue {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}

impl From<Vec<LiveValue>> for LiveValue {
    fn from(value: Vec<LiveValue>) -> Self {
        Self::List(value)
    }
}

impl From<BTreeMap<String, LiveValue>> for LiveValue {
    fn from(value: BTreeMap<String, LiveValue>) -> Self {
        Self::Map(value)
    }
}

impl From<&LiveValue> for LoroValue {
    fn from(value: &LiveValue) -> Self {
        match value {
            LiveValue::Null => Self::Null,
            LiveValue::Bool(boolean) => Self::Bool(*boolean),
            LiveValue::Int(integer) => Self::I64(*integer),
            LiveValue::Float(float) => Self::Double(*float),
            LiveValue::String(text) => Self::String(text.clone().into()),
            LiveValue::List(items) => {
                let converted: Vec<LoroValue> = items.iter().map(Self::from).collect();

                Self::List(LoroListValue::from(converted))
            }
            LiveValue::Map(entries) => {
                let mut converted = HashMap::with_capacity(entries.len());

                for (key, val) in entries {
                    converted.insert(key.clone(), Self::from(val));
                }

                Self::Map(LoroMapValue::from(converted))
            }
        }
    }
}

impl From<LiveValue> for LoroValue {
    fn from(value: LiveValue) -> Self {
        Self::from(&value)
    }
}

impl From<&LoroValue> for LiveValue {
    fn from(value: &LoroValue) -> Self {
        match value {
            LoroValue::Null => Self::Null,
            LoroValue::Bool(boolean) => Self::Bool(*boolean),
            LoroValue::Double(float) => {
                if float.is_finite() {
                    Self::Float(*float)
                } else {
                    Self::Null
                }
            }
            LoroValue::I64(integer) => Self::Int(*integer),
            LoroValue::Binary(bytes) => Self::List(
                bytes
                    .iter()
                    .map(|byte| Self::Int(i64::from(*byte)))
                    .collect(),
            ),
            LoroValue::String(text) => Self::String(text.as_str().to_owned()),
            LoroValue::List(items) => Self::List(items.iter().map(Self::from).collect()),
            LoroValue::Map(entries) => {
                let mut map = BTreeMap::new();

                for (key, val) in entries.iter() {
                    map.insert(key.clone(), Self::from(val));
                }

                Self::Map(map)
            }
            LoroValue::Container(container_id) => Self::String(container_id.to_string()),
        }
    }
}

impl From<LoroValue> for LiveValue {
    fn from(value: LoroValue) -> Self {
        Self::from(&value)
    }
}

impl From<&LiveValue> for Value {
    fn from(value: &LiveValue) -> Self {
        match value {
            LiveValue::Null => Self::Null,
            LiveValue::Bool(boolean) => Self::Bool(*boolean),
            LiveValue::Int(integer) => Self::Number(Number::from(*integer)),
            LiveValue::Float(float) => Number::from_f64(*float)
                .map(Self::Number)
                .unwrap_or(Self::Null),
            LiveValue::String(text) => Self::String(text.clone()),
            LiveValue::List(items) => Self::Array(items.iter().map(Self::from).collect()),
            LiveValue::Map(entries) => {
                let mut map = Map::with_capacity(entries.len());

                for (key, val) in entries {
                    map.insert(key.clone(), Self::from(val));
                }

                Self::Object(map)
            }
        }
    }
}

impl From<LiveValue> for Value {
    fn from(value: LiveValue) -> Self {
        Self::from(&value)
    }
}

impl From<Value> for LiveValue {
    fn from(value: Value) -> Self {
        match value {
            Value::Null => Self::Null,
            Value::Bool(boolean) => Self::Bool(boolean),
            Value::Number(number) => {
                if let Some(integer) = number.as_i64() {
                    Self::Int(integer)
                } else if let Some(float) = number.as_f64() {
                    Self::Float(float)
                } else {
                    Self::Null
                }
            }
            Value::String(text) => Self::String(text),
            Value::Array(items) => Self::List(items.into_iter().map(Self::from).collect()),
            Value::Object(entries) => Self::Map(
                entries
                    .into_iter()
                    .map(|(key, val)| (key, Self::from(val)))
                    .collect(),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_json_and_loro_values_including_prefixed_strings() {
        let json_str = r#"{"flag":true,"count":42,"ratio":1.5,"note":"🦜:not-a-container","items":[null,"ok"]}"#;

        let parsed: LiveValue = serde_json::from_str(json_str).unwrap();
        let loro = LoroValue::from(&parsed);
        let restored = LiveValue::from(&loro);

        assert_eq!(restored, parsed);

        let as_json = Value::from(&restored);

        assert_eq!(as_json["note"], serde_json::json!("🦜:not-a-container"));
        assert_eq!(as_json["count"], serde_json::json!(42));
    }
}
