//! Plugin parameter schemas and API manifest types.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Number;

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

/// Metadata and input schema for one plugin RPC method.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MethodDescriptor {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub input_schema: ParameterSchema,
}

/// Metadata for one event a plugin may emit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventDescriptor {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Machine-readable description of a plugin's RPC, event, and config surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginApiManifest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_schema: Option<ParameterSchema>,
    pub methods: Vec<MethodDescriptor>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<EventDescriptor>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn serializes_object_and_nonzero_schemas_as_json_schema() {
        let schema = ParameterSchema::object()
            .with_property(
                "limit",
                ParameterSchema::integer()
                    .with_minimum(1u16)
                    .with_maximum(u16::MAX)
                    .with_description("Maximum items to return"),
                true,
            )
            .with_property(
                "after",
                ParameterSchema::string().with_description("Omit to start from the first page"),
                false,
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

    #[test]
    fn serializes_manifest_with_config_schema_and_events() {
        let manifest = PluginApiManifest {
            description: Some("Workspace plugin".into()),
            config_schema: Some(ParameterSchema::object().with_property(
                "plugins",
                ParameterSchema::array(ParameterSchema::object()),
                false,
            )),
            methods: vec![MethodDescriptor {
                name: "list_workspaces".into(),
                description: Some("List child instances".into()),
                input_schema: ParameterSchema::object(),
            }],
            events: vec![EventDescriptor {
                name: "workspace.entry_created".into(),
                description: Some("Emitted when an entry is created".into()),
            }],
        };

        let encoded = serde_json::to_value(&manifest).unwrap();
        let decoded: PluginApiManifest = serde_json::from_value(encoded.clone()).unwrap();

        assert_eq!(decoded, manifest);
        assert_eq!(encoded["events"][0]["name"], "workspace.entry_created");
        assert_eq!(encoded["config_schema"]["type"], "object");
    }
}
