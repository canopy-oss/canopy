use std::{fmt, str::FromStr};

use canopy_server_repositories::{tenant::TenantId, users::UserId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid OAuth subject format")]
pub struct InvalidOAuthSubject;

/// Multi-tenant OAuth subject encoded as `{tenant_id}:{user_id}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CanopyOAuthSubject {
    pub tenant_id: TenantId,
    pub user_id: UserId,
}

impl CanopyOAuthSubject {
    pub fn new(tenant_id: TenantId, user_id: UserId) -> Self {
        Self { tenant_id, user_id }
    }
}

impl fmt::Display for CanopyOAuthSubject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.tenant_id, self.user_id)
    }
}

impl FromStr for CanopyOAuthSubject {
    type Err = InvalidOAuthSubject;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (tenant, user) = value.split_once(':').ok_or(InvalidOAuthSubject)?;

        if user.contains(':') {
            return Err(InvalidOAuthSubject);
        }

        let tenant_id = tenant.parse().map_err(|_| InvalidOAuthSubject)?;
        let user_id = user.parse().map_err(|_| InvalidOAuthSubject)?;

        Ok(Self { tenant_id, user_id })
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    #[test]
    fn round_trips_tenant_and_user_ids() {
        let subject = CanopyOAuthSubject::new(
            TenantId::from(Uuid::from_u128(1)),
            UserId::from(Uuid::from_u128(2)),
        );

        let parsed: CanopyOAuthSubject = subject.to_string().parse().unwrap();

        assert_eq!(parsed, subject);
    }

    #[test]
    fn rejects_malformed_subjects() {
        for invalid in [
            "",
            "not-a-uuid",
            "a:b:c",
            "00000000-0000-0000-0000-000000000001",
        ] {
            assert_eq!(
                invalid.parse::<CanopyOAuthSubject>(),
                Err(InvalidOAuthSubject)
            );
        }
    }
}
