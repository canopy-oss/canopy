use std::env::{VarError::NotPresent, var};

use anyhow::{Context, bail};

use super::{AccessToken, ServerOrigin};

pub(super) struct ApiCredential {
    pub origin: ServerOrigin,
    pub token: AccessToken,
}

impl ApiCredential {
    pub(super) fn from_env() -> anyhow::Result<Option<Self>> {
        let server = var("CANOPY_CLI_SERVER");
        let token = var("CANOPY_CLI_ACCESS_TOKEN");

        match (server, token) {
            (Err(NotPresent), Err(NotPresent)) => Ok(None),
            (Ok(server), Ok(token)) => Ok(Some(Self {
                origin: server.parse()?,
                token: token
                    .try_into()
                    .context("invalid CANOPY_CLI_ACCESS_TOKEN")?,
            })),
            (Err(NotPresent), _) | (_, Err(NotPresent)) => {
                bail!("set CANOPY_CLI_SERVER and CANOPY_CLI_ACCESS_TOKEN together")
            }
            (Err(_), _) => bail!("invalid CANOPY_CLI_SERVER"),
            (_, Err(_)) => bail!("invalid CANOPY_CLI_ACCESS_TOKEN"),
        }
    }
}
