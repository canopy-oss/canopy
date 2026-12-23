use canopy_protocol::TenantId;
use canopy_server_repositories::users::UserId;

use crate::object_storage::ObjectKey;

/// Unprefixed object storage key for a tenant-scoped user profile image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct UserProfileImageKey {
    tenant_id: TenantId,
    user_id: UserId,
}

impl UserProfileImageKey {
    pub(crate) fn new(tenant_id: TenantId, user_id: UserId) -> Self {
        Self { tenant_id, user_id }
    }
}

impl From<UserProfileImageKey> for ObjectKey {
    fn from(key: UserProfileImageKey) -> Self {
        ObjectKey::from_owned_unchecked(format!("{}/{}", key.tenant_id, key.user_id))
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    #[test]
    fn converts_into_a_valid_object_key() {
        let tenant_id: TenantId = Uuid::from_u128(1).into();
        let user_id: UserId = Uuid::from_u128(2).into();
        let key: ObjectKey = UserProfileImageKey::new(tenant_id, user_id).into();

        assert_eq!(key.as_str(), format!("{tenant_id}/{user_id}"));
        assert_eq!(key.as_str().parse::<ObjectKey>().unwrap(), key);
    }
}
