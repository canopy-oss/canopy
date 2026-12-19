use std::str::FromStr;

use serde::{Deserialize, Serialize};

const MAX_LEN: usize = 262_144;

/// Validated system prompt for an agent user.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AgentSystemPrompt(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid agent system prompt")]
pub struct InvalidAgentSystemPrompt;

impl TryFrom<String> for AgentSystemPrompt {
    type Error = InvalidAgentSystemPrompt;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let trimmed = value.trim();

        if trimmed.is_empty()
            || trimmed.chars().count() > MAX_LEN
            || trimmed
                .chars()
                .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
        {
            return Err(InvalidAgentSystemPrompt);
        }

        Ok(Self(trimmed.to_owned()))
    }
}

impl FromStr for AgentSystemPrompt {
    type Err = InvalidAgentSystemPrompt;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.to_owned().try_into()
    }
}

impl AsRef<str> for AgentSystemPrompt {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for AgentSystemPrompt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<AgentSystemPrompt> for String {
    fn from(value: AgentSystemPrompt) -> Self {
        value.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_and_accepts_multiline_prompts() {
        let prompt: AgentSystemPrompt = "  You are a helpful assistant.\nBe concise.  "
            .parse()
            .unwrap();

        assert_eq!(prompt.as_ref(), "You are a helpful assistant.\nBe concise.");
        assert!(AgentSystemPrompt::try_from("a".repeat(MAX_LEN)).is_ok());
    }

    #[test]
    fn rejects_empty_oversized_or_control_prompts() {
        for invalid in ["", "   ", "\t\n", "bad\0prompt"] {
            assert_eq!(
                invalid.parse::<AgentSystemPrompt>(),
                Err(InvalidAgentSystemPrompt)
            );
        }

        assert_eq!(
            AgentSystemPrompt::try_from("a".repeat(MAX_LEN + 1)),
            Err(InvalidAgentSystemPrompt)
        );
    }
}
