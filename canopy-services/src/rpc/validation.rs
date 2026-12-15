use super::{InvocationOutput, PluginData, PluginExecutorError, PluginServiceError};

const MAX_EVENTS_PER_INVOCATION: usize = 64;
const MAX_EVENT_NAME_BYTES: usize = 128;

/// Validates RPC request and plugin-produced payloads against service size and cardinality limits.
pub(crate) trait ValidatePayload {
    fn validate(&self, max_payload_bytes: usize) -> Result<(), PluginServiceError>;
}

impl ValidatePayload for str {
    fn validate(&self, max_payload_bytes: usize) -> Result<(), PluginServiceError> {
        if self.len() > max_payload_bytes {
            return Err(PluginServiceError::PayloadTooLarge);
        }

        Ok(())
    }
}

impl<T> ValidatePayload for PluginData<T> {
    fn validate(&self, max_payload_bytes: usize) -> Result<(), PluginServiceError> {
        if self.raw_bytes > max_payload_bytes {
            return Err(PluginServiceError::PluginFault(anyhow::anyhow!(
                "plugin output exceeds {max_payload_bytes} bytes"
            )));
        }

        Ok(())
    }
}

impl ValidatePayload for InvocationOutput {
    fn validate(&self, max_payload_bytes: usize) -> Result<(), PluginServiceError> {
        self.data.validate(max_payload_bytes)?;
        self.events.validate(max_payload_bytes)?;

        if self.events.value.len() > MAX_EVENTS_PER_INVOCATION {
            return Err(PluginServiceError::PluginFault(anyhow::anyhow!(
                "plugin emitted more than {MAX_EVENTS_PER_INVOCATION} events"
            )));
        }

        for emitted in &self.events.value {
            if emitted.name.is_empty() || emitted.name.len() > MAX_EVENT_NAME_BYTES {
                return Err(PluginServiceError::PluginFault(anyhow::anyhow!(
                    "plugin event name must be between 1 and {MAX_EVENT_NAME_BYTES} bytes"
                )));
            }
        }

        Ok(())
    }
}

impl ValidatePayload for PluginExecutorError {
    fn validate(&self, max_payload_bytes: usize) -> Result<(), PluginServiceError> {
        match self {
            Self::PluginError(status) => status.validate(max_payload_bytes),
            _ => Ok(()),
        }
    }
}

impl ValidatePayload for Result<InvocationOutput, PluginExecutorError> {
    fn validate(&self, max_payload_bytes: usize) -> Result<(), PluginServiceError> {
        match self {
            Ok(output) => output.validate(max_payload_bytes),
            Err(error) => error.validate(max_payload_bytes),
        }
    }
}

#[cfg(test)]
mod tests {
    use canopy_protocol::{
        PluginPolicy,
        rpc::{PluginStatus, RpcCode},
    };

    use crate::rpc::EmittedPluginEvent;

    use super::*;

    fn sample_event(name: impl Into<String>) -> EmittedPluginEvent {
        EmittedPluginEvent {
            name: name.into(),
            payload: serde_json::json!({}),
            access: PluginPolicy::Public,
        }
    }

    #[test]
    fn request_str_enforces_max_payload_bytes() {
        "hello".validate(5).unwrap();

        assert!(matches!(
            "hello!".validate(5),
            Err(PluginServiceError::PayloadTooLarge)
        ));
    }

    #[test]
    fn plugin_data_enforces_max_payload_bytes() {
        let data = PluginData::new("payload", 64);

        data.validate(64).unwrap();

        assert!(matches!(
            data.validate(63),
            Err(PluginServiceError::PluginFault(_))
        ));
    }

    #[test]
    fn invocation_output_enforces_size_count_and_event_name_bounds() {
        let valid = InvocationOutput {
            data: PluginData::new(serde_json::json!({}), 16),
            events: PluginData::new(vec![sample_event("todo.created")], 16),
        };

        valid.validate(16).unwrap();

        let oversized_data = InvocationOutput {
            data: PluginData::new(serde_json::json!({}), 17),
            events: PluginData::new(vec![], 0),
        };

        assert!(matches!(
            oversized_data.validate(16),
            Err(PluginServiceError::PluginFault(_))
        ));

        let oversized_events = InvocationOutput {
            data: PluginData::new(serde_json::json!({}), 0),
            events: PluginData::new(vec![sample_event("todo.created")], 17),
        };

        assert!(matches!(
            oversized_events.validate(16),
            Err(PluginServiceError::PluginFault(_))
        ));

        let too_many = InvocationOutput {
            data: PluginData::new(serde_json::json!({}), 0),
            events: PluginData::new(
                (0..=MAX_EVENTS_PER_INVOCATION)
                    .map(|i| sample_event(format!("event.{i}")))
                    .collect(),
                0,
            ),
        };

        assert!(matches!(
            too_many.validate(1024),
            Err(PluginServiceError::PluginFault(_))
        ));

        let empty_name = InvocationOutput {
            data: PluginData::new(serde_json::json!({}), 0),
            events: PluginData::new(vec![sample_event("")], 0),
        };

        assert!(matches!(
            empty_name.validate(1024),
            Err(PluginServiceError::PluginFault(_))
        ));

        let long_name = InvocationOutput {
            data: PluginData::new(serde_json::json!({}), 0),
            events: PluginData::new(vec![sample_event("a".repeat(MAX_EVENT_NAME_BYTES + 1))], 0),
        };

        assert!(matches!(
            long_name.validate(1024),
            Err(PluginServiceError::PluginFault(_))
        ));
    }

    #[test]
    fn invocation_outcome_validates_plugin_error_details() {
        let valid: Result<InvocationOutput, PluginExecutorError> =
            Err(PluginExecutorError::PluginError(PluginData::new(
                PluginStatus::new(RpcCode::InvalidArgument, "bad"),
                16,
            )));

        valid.validate(16).unwrap();

        assert!(matches!(
            valid.validate(15),
            Err(PluginServiceError::PluginFault(_))
        ));
    }
}
