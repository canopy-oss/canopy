//! Plugin parameter schemas and API manifest types.

use std::{
    collections::{BTreeMap, HashMap},
    num::{NonZeroU8, NonZeroU16, NonZeroU32, NonZeroU64, NonZeroUsize},
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Number;
use uuid::Uuid;

use crate::{
    ChildCursor, CollectionKey, Direction, GroupId, PluginIdentity, PluginInstanceId, PluginName,
    PluginVersion, RangeKey, TenantId, UserId,
};

/// Primitive or structural JSON Schema type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SchemaType {
    String,
    Integer,
    Number,
    Boolean,
    Array,
    Object,
}

/// JSON Schema `additionalProperties` constraint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AdditionalProperties {
    Bool(bool),
    Schema(Box<ParameterSchema>),
}

/// Documented constant value inside a string enum `oneOf` schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnumVariantSchema {
    #[serde(rename = "const")]
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// JSON Schema node describing a plugin RPC parameter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParameterSchema {
    #[serde(rename = "type")]
    pub schema_type: SchemaType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maximum: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Box<ParameterSchema>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, ParameterSchema>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required: Vec<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "additionalProperties"
    )]
    pub additional_properties: Option<AdditionalProperties>,
    #[serde(default, skip_serializing_if = "Vec::is_empty", rename = "enum")]
    pub enum_values: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty", rename = "oneOf")]
    pub one_of: Vec<EnumVariantSchema>,
}

impl ParameterSchema {
    fn base(schema_type: SchemaType) -> Self {
        Self {
            schema_type,
            description: None,
            format: None,
            minimum: None,
            maximum: None,
            items: None,
            properties: BTreeMap::new(),
            required: Vec::new(),
            additional_properties: None,
            enum_values: Vec::new(),
            one_of: Vec::new(),
        }
    }

    pub fn string() -> Self {
        Self::base(SchemaType::String)
    }

    pub fn integer() -> Self {
        Self::base(SchemaType::Integer)
    }

    pub fn number() -> Self {
        Self::base(SchemaType::Number)
    }

    pub fn boolean() -> Self {
        Self::base(SchemaType::Boolean)
    }

    pub fn array(items: ParameterSchema) -> Self {
        let mut schema = Self::base(SchemaType::Array);
        schema.items = Some(Box::new(items));

        schema
    }

    pub fn object() -> Self {
        let mut schema = Self::base(SchemaType::Object);
        schema.additional_properties = Some(AdditionalProperties::Bool(false));

        schema
    }

    pub fn map(values: ParameterSchema) -> Self {
        let mut schema = Self::base(SchemaType::Object);
        schema.additional_properties = Some(AdditionalProperties::Schema(Box::new(values)));

        schema
    }

    pub fn string_enum(variants: Vec<EnumVariantSchema>) -> Self {
        let mut schema = Self::string();
        let has_descriptions = variants.iter().any(|variant| variant.description.is_some());

        if has_descriptions {
            schema.one_of = variants;
        } else {
            schema.enum_values = variants.into_iter().map(|variant| variant.value).collect();
        }

        schema
    }

    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());

        self
    }

    pub fn with_format(mut self, format: impl Into<String>) -> Self {
        self.format = Some(format.into());

        self
    }

    pub fn with_minimum(mut self, minimum: impl Into<Number>) -> Self {
        self.minimum = Some(minimum.into());

        self
    }

    pub fn with_maximum(mut self, maximum: impl Into<Number>) -> Self {
        self.maximum = Some(maximum.into());

        self
    }

    pub fn with_property(
        mut self,
        name: impl Into<String>,
        schema: ParameterSchema,
        required: bool,
    ) -> Self {
        let name = name.into();

        if required {
            self.required.push(name.clone());
        }

        self.properties.insert(name, schema);

        self
    }
}

/// Describes a type that can be accepted as a plugin RPC parameter.
pub trait CanopyParameter {
    const REQUIRED: bool = true;

    fn schema() -> ParameterSchema;
}

macro_rules! impl_schema_parameter {
    ($($ty:ty => $schema:expr),* $(,)?) => {
        $(
            impl CanopyParameter for $ty {
                fn schema() -> ParameterSchema {
                    $schema
                }
            }
        )*
    };
}

macro_rules! impl_bounded_int_parameter {
    ($($ty:ty => ($min:expr, $max:expr)),* $(,)?) => {
        $(
            impl CanopyParameter for $ty {
                fn schema() -> ParameterSchema {
                    ParameterSchema::integer()
                        .with_minimum($min)
                        .with_maximum($max)
                }
            }
        )*
    };
}

impl_schema_parameter! {
    String => ParameterSchema::string(),
    &str => ParameterSchema::string(),
    PluginName => ParameterSchema::string(),
    PluginVersion => ParameterSchema::string(),
    CollectionKey => ParameterSchema::string(),
    RangeKey => ParameterSchema::string(),
    bool => ParameterSchema::boolean(),
    isize => ParameterSchema::integer(),
    usize => ParameterSchema::integer().with_minimum(0u64),
    NonZeroUsize => ParameterSchema::integer().with_minimum(1u64),
    f32 => ParameterSchema::number(),
    f64 => ParameterSchema::number(),
    Uuid => ParameterSchema::string().with_format("uuid"),
    DateTime<Utc> => ParameterSchema::string().with_format("date-time"),
    PluginInstanceId => ParameterSchema::string().with_format("uuid"),
    TenantId => ParameterSchema::string().with_format("uuid"),
    UserId => ParameterSchema::string().with_format("uuid"),
    GroupId => ParameterSchema::string().with_format("uuid"),
}

impl_bounded_int_parameter! {
    i8 => (i8::MIN, i8::MAX),
    i16 => (i16::MIN, i16::MAX),
    i32 => (i32::MIN, i32::MAX),
    i64 => (i64::MIN, i64::MAX),
    u8 => (0u8, u8::MAX),
    u16 => (0u16, u16::MAX),
    u32 => (0u32, u32::MAX),
    u64 => (0u64, u64::MAX),
    NonZeroU8 => (1u8, u8::MAX),
    NonZeroU16 => (1u16, u16::MAX),
    NonZeroU32 => (1u32, u32::MAX),
    NonZeroU64 => (1u64, u64::MAX),
}

impl<T: CanopyParameter> CanopyParameter for Option<T> {
    const REQUIRED: bool = false;

    fn schema() -> ParameterSchema {
        T::schema()
    }
}

impl<T: CanopyParameter> CanopyParameter for Vec<T> {
    fn schema() -> ParameterSchema {
        ParameterSchema::array(T::schema())
    }
}

impl<T: CanopyParameter> CanopyParameter for BTreeMap<String, T> {
    fn schema() -> ParameterSchema {
        ParameterSchema::map(T::schema())
    }
}

impl<T: CanopyParameter, S> CanopyParameter for HashMap<String, T, S> {
    fn schema() -> ParameterSchema {
        ParameterSchema::map(T::schema())
    }
}

impl CanopyParameter for PluginIdentity {
    fn schema() -> ParameterSchema {
        ParameterSchema::object()
            .with_property("name", PluginName::schema(), true)
            .with_property("version", PluginVersion::schema(), true)
    }
}

impl CanopyParameter for ChildCursor {
    fn schema() -> ParameterSchema {
        ParameterSchema::object()
            .with_property(
                "created_at",
                DateTime::<Utc>::schema().with_description("Creation timestamp of the last item"),
                true,
            )
            .with_property(
                "id",
                PluginInstanceId::schema().with_description("Plugin instance ID of the last item"),
                true,
            )
    }
}

impl CanopyParameter for Direction {
    fn schema() -> ParameterSchema {
        ParameterSchema::string_enum(vec![
            EnumVariantSchema {
                value: "asc".into(),
                description: None,
            },
            EnumVariantSchema {
                value: "desc".into(),
                description: None,
            },
        ])
    }
}

/// Metadata and input schema for one plugin RPC method.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MethodDescriptor {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub input_schema: ParameterSchema,
}

/// Machine-readable description of a plugin's RPC surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginApiManifest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub methods: Vec<MethodDescriptor>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn option_marks_parameter_optional_and_preserves_inner_schema() {
        const { assert!(String::REQUIRED) };
        const { assert!(!Option::<String>::REQUIRED) };
        assert_eq!(Option::<String>::schema(), ParameterSchema::string());
    }

    #[test]
    fn serializes_object_and_nonzero_schemas_as_json_schema() {
        let schema = ParameterSchema::object()
            .with_property(
                "limit",
                NonZeroU16::schema().with_description("Maximum items to return"),
                NonZeroU16::REQUIRED,
            )
            .with_property(
                "after",
                Option::<String>::schema().with_description("Omit to start from the first page"),
                Option::<String>::REQUIRED,
            );

        let value = serde_json::to_value(&schema).unwrap();

        assert_eq!(
            value,
            json!({
                "type": "object",
                "properties": {
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 65535,
                        "description": "Maximum items to return"
                    },
                    "after": {
                        "type": "string",
                        "description": "Omit to start from the first page"
                    }
                },
                "required": ["limit"],
                "additionalProperties": false
            })
        );
    }

    #[test]
    fn serializes_plain_and_documented_string_enums() {
        let plain = ParameterSchema::string_enum(vec![
            EnumVariantSchema {
                value: "asc".into(),
                description: None,
            },
            EnumVariantSchema {
                value: "desc".into(),
                description: None,
            },
        ]);

        assert_eq!(
            serde_json::to_value(&plain).unwrap(),
            json!({
                "type": "string",
                "enum": ["asc", "desc"]
            })
        );

        let documented = ParameterSchema::string_enum(vec![
            EnumVariantSchema {
                value: "asc".into(),
                description: Some("Oldest first".into()),
            },
            EnumVariantSchema {
                value: "desc".into(),
                description: Some("Newest first".into()),
            },
        ]);

        assert_eq!(
            serde_json::to_value(&documented).unwrap(),
            json!({
                "type": "string",
                "oneOf": [
                    { "const": "asc", "description": "Oldest first" },
                    { "const": "desc", "description": "Newest first" }
                ]
            })
        );
    }
}
