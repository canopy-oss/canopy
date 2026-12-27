//! Tenant role, plugin instance, and policy authorization.

use std::sync::Arc;

use canopy_protocol::{ApiScope, PluginPolicy, TenantId, UserId};
use canopy_server_repositories::{
    plugin::{
        AccessMode, AccessScope, InstanceAccess, PluginInstanceId, PluginRepository,
        PluginRepositoryError,
    },
    tenant::{TenantRepository, TenantRepositoryError},
    users::{UserRepository, UserRepositoryError, UserRole, UserStatus},
};

use crate::authn::AuthenticatedPrincipal;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessRequirement {
    /// Active tenant user holding one of the listed roles, using a credential with `scope`.
    TenantRole {
        roles: &'static [UserRole],
        scope: ApiScope,
    },
    /// Active tenant user with access to the plugin instance.
    PluginInstance(PluginInstanceId),
    /// Policy check for an active tenant user.
    Policy(PluginPolicy),
}

#[derive(Debug, thiserror::Error)]
pub enum AuthorizationError {
    #[error("access denied")]
    Forbidden,
    #[error("credential lacks required scope: {0}")]
    InsufficientScope(ApiScope),
    #[error("authorization check failed: {0}")]
    Internal(#[source] anyhow::Error),
}

impl From<UserRepositoryError> for AuthorizationError {
    fn from(error: UserRepositoryError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<TenantRepositoryError> for AuthorizationError {
    fn from(error: TenantRepositoryError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<PluginRepositoryError> for AuthorizationError {
    fn from(error: PluginRepositoryError) -> Self {
        Self::Internal(error.into())
    }
}

fn allows(access: &InstanceAccess) -> bool {
    match access.mode {
        AccessMode::Public => true,
        AccessMode::Membership => access.member,
        AccessMode::Inherited => false,
    }
}

/// Checks the explicit policy at the end of an inheritance chain.
fn visible(path: &[InstanceAccess]) -> bool {
    path.iter().any(allows)
}

/// Checks a direct child of an authorized instance.
fn visible_child(access: &InstanceAccess) -> bool {
    access.mode == AccessMode::Inherited || allows(access)
}

pub struct AuthorizationService {
    users: Arc<dyn UserRepository>,
    tenants: Arc<dyn TenantRepository>,
    plugins: Arc<dyn PluginRepository>,
}

impl AuthorizationService {
    pub fn new(
        users: Arc<dyn UserRepository>,
        tenants: Arc<dyn TenantRepository>,
        plugins: Arc<dyn PluginRepository>,
    ) -> Self {
        Self {
            users,
            tenants,
            plugins,
        }
    }

    /// Authorizes `user_id` in `tenant_id` to access `instance_id`.
    #[tracing::instrument(skip_all, level = "debug", fields(%tenant_id, %user_id, %instance_id))]
    pub async fn authorize_user_plugin_instance(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        instance_id: PluginInstanceId,
    ) -> Result<(), AuthorizationError> {
        let path = self
            .plugins
            .access_path(tenant_id, user_id, instance_id)
            .await?;

        if visible(&path) {
            Ok(())
        } else {
            Err(AuthorizationError::Forbidden)
        }
    }

    /// Authorizes `user_id` in `tenant_id` against `policy`.
    #[tracing::instrument(skip_all, level = "debug", fields(%tenant_id, %user_id))]
    pub async fn authorize_user_policy(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        policy: &PluginPolicy,
    ) -> Result<(), AuthorizationError> {
        match policy {
            PluginPolicy::Inherited | PluginPolicy::Public => Ok(()),
            PluginPolicy::Membership { users, groups } => {
                if users.contains(&user_id) {
                    return Ok(());
                }

                if !groups.is_empty()
                    && self
                        .tenants
                        .is_user_in_any_group(tenant_id, user_id, groups)
                        .await?
                {
                    return Ok(());
                }

                Err(AuthorizationError::Forbidden)
            }
        }
    }

    /// Authorizes an active tenant `Owner` or `Admin` principal holding `scope`.
    #[tracing::instrument(
        skip_all,
        level = "debug",
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, scope = scope.as_str())
    )]
    pub async fn authorize_tenant_manager(
        &self,
        principal: &AuthenticatedPrincipal,
        scope: ApiScope,
    ) -> Result<(), AuthorizationError> {
        self.authorize(
            principal,
            &AccessRequirement::TenantRole {
                roles: &[UserRole::Owner, UserRole::Admin],
                scope,
            },
        )
        .await
    }

    #[tracing::instrument(
        skip_all,
        level = "debug",
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id)
    )]
    pub async fn authorize(
        &self,
        principal: &AuthenticatedPrincipal,
        requirement: &AccessRequirement,
    ) -> Result<(), AuthorizationError> {
        let tenant_id = principal.tenant_id;
        let user_id = principal.user_id;

        match requirement {
            AccessRequirement::TenantRole { roles, scope } => {
                if !principal.has_scope((*scope).into()) {
                    return Err(AuthorizationError::InsufficientScope(*scope));
                }

                let user = self
                    .users
                    .get(tenant_id, user_id)
                    .await?
                    .filter(|user| user.status == UserStatus::Active);

                match user {
                    Some(user) if roles.contains(&user.role) => Ok(()),
                    _ => Err(AuthorizationError::Forbidden),
                }
            }
            AccessRequirement::PluginInstance(instance_id) => {
                self.authorize_user_plugin_instance(tenant_id, user_id, *instance_id)
                    .await
            }
            AccessRequirement::Policy(policy) => {
                self.authorize_user_policy(tenant_id, user_id, policy).await
            }
        }
    }

    /// Evaluates pre-fetched instance access facts for `scope`.
    pub fn evaluate_access(
        facts: &[InstanceAccess],
        scope: AccessScope,
    ) -> Result<(), AuthorizationError> {
        let allowed = match scope {
            AccessScope::Ancestors => visible(facts),
            AccessScope::Subtree => !facts.is_empty() && facts.iter().all(visible_child),
        };

        if allowed {
            Ok(())
        } else {
            Err(AuthorizationError::Forbidden)
        }
    }
}

#[cfg(test)]
mod tests {
    use canopy_protocol::{GroupId, TenantId, UserId};
    use canopy_server_repositories::{
        plugin::MockPluginRepository,
        tenant::MockTenantRepository,
        users::{HumanDetails, MockUserRepository, User, UserDetails},
    };
    use chrono::Utc;
    use oauth_as::{ClientId, ScopeSet};
    use uuid::Uuid;

    use crate::authn::AuthenticationContext;

    use super::*;

    fn tenant_id() -> TenantId {
        TenantId::from(Uuid::from_u128(1))
    }

    fn user_id(n: u128) -> UserId {
        UserId::from(Uuid::from_u128(n))
    }

    fn session_principal(n: u128) -> AuthenticatedPrincipal {
        AuthenticatedPrincipal::session(tenant_id(), user_id(n), Uuid::from_u128(99))
    }

    fn oauth_principal(n: u128, scopes: &str) -> AuthenticatedPrincipal {
        AuthenticatedPrincipal {
            tenant_id: tenant_id(),
            user_id: user_id(n),
            authentication: AuthenticationContext::OAuth {
                client_id: ClientId::new("canopy-cli"),
                scopes: ScopeSet::parse(scopes).unwrap(),
                family_id: None,
                token_id: "tok".into(),
            },
        }
    }

    fn instance_id(n: u128) -> PluginInstanceId {
        PluginInstanceId::from(Uuid::from_u128(n))
    }

    fn group_id(n: u128) -> GroupId {
        GroupId::from(Uuid::from_u128(n))
    }

    fn sample_user(id: UserId, status: UserStatus, role: UserRole) -> User {
        let now = Utc::now();

        User {
            id,
            display_name: "Test User".into(),
            status,
            role,
            revision: 1,
            details: UserDetails::Human(HumanDetails {
                email: "test@example.com".into(),
                email_verified: true,
            }),
            created_at: now,
        }
    }

    fn service(
        users: MockUserRepository,
        tenants: MockTenantRepository,
        plugins: MockPluginRepository,
    ) -> AuthorizationService {
        AuthorizationService::new(Arc::new(users), Arc::new(tenants), Arc::new(plugins))
    }

    #[tokio::test]
    async fn tenant_role_allows_active_matching_role() {
        let mut users = MockUserRepository::new();

        users
            .expect_get()
            .returning(|_, id| Ok(Some(sample_user(id, UserStatus::Active, UserRole::Admin))));

        let authz = service(
            users,
            MockTenantRepository::new(),
            MockPluginRepository::new(),
        );

        let requirement = AccessRequirement::TenantRole {
            roles: &[UserRole::Owner, UserRole::Admin],
            scope: ApiScope::AdminWrite,
        };

        assert!(
            authz
                .authorize(&session_principal(10), &requirement)
                .await
                .is_ok()
        );

        assert!(
            authz
                .authorize(&oauth_principal(10, "api:admin:write"), &requirement)
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn tenant_role_rejects_oauth_token_missing_required_admin_scope() {
        let authz = service(
            MockUserRepository::new(),
            MockTenantRepository::new(),
            MockPluginRepository::new(),
        );

        let requirement = AccessRequirement::TenantRole {
            roles: &[UserRole::Owner, UserRole::Admin],
            scope: ApiScope::AdminWrite,
        };

        for scopes in ["api:read", "api:write", "api:admin:read", "mcp:access"] {
            let result = authz
                .authorize(&oauth_principal(10, scopes), &requirement)
                .await;

            assert!(matches!(
                result,
                Err(AuthorizationError::InsufficientScope(ApiScope::AdminWrite))
            ));
        }
    }

    #[tokio::test]
    async fn tenant_role_rejects_wrong_role_inactive_or_missing_user() {
        for candidate in [
            Some(sample_user(
                user_id(10),
                UserStatus::Active,
                UserRole::Member,
            )),
            Some(sample_user(
                user_id(10),
                UserStatus::Inactive,
                UserRole::Owner,
            )),
            None,
        ] {
            let mut users = MockUserRepository::new();

            users
                .expect_get()
                .returning(move |_, _| Ok(candidate.clone()));

            let authz = service(
                users,
                MockTenantRepository::new(),
                MockPluginRepository::new(),
            );

            let result = authz
                .authorize(
                    &session_principal(10),
                    &AccessRequirement::TenantRole {
                        roles: &[UserRole::Owner, UserRole::Admin],
                        scope: ApiScope::AdminRead,
                    },
                )
                .await;

            assert!(matches!(result, Err(AuthorizationError::Forbidden)));
        }
    }

    #[tokio::test]
    async fn plugin_instance_allows_public_and_membership_and_rejects_non_member() {
        let cases = [
            (
                vec![InstanceAccess {
                    id: instance_id(1),
                    mode: AccessMode::Public,
                    member: false,
                }],
                true,
            ),
            (
                vec![
                    InstanceAccess {
                        id: instance_id(2),
                        mode: AccessMode::Inherited,
                        member: false,
                    },
                    InstanceAccess {
                        id: instance_id(1),
                        mode: AccessMode::Membership,
                        member: true,
                    },
                ],
                true,
            ),
            (
                vec![InstanceAccess {
                    id: instance_id(1),
                    mode: AccessMode::Membership,
                    member: false,
                }],
                false,
            ),
            (vec![], false),
        ];

        for (path, expected_ok) in cases {
            let mut plugins = MockPluginRepository::new();

            plugins
                .expect_access_path()
                .returning(move |_, _, _| Ok(path.clone()));

            let authz = service(
                MockUserRepository::new(),
                MockTenantRepository::new(),
                plugins,
            );

            let result = authz
                .authorize(
                    &session_principal(10),
                    &AccessRequirement::PluginInstance(instance_id(2)),
                )
                .await;

            assert_eq!(result.is_ok(), expected_ok);
        }
    }

    #[tokio::test]
    async fn policy_allows_inherited_public_direct_user_and_group_member() {
        let authz = service(
            MockUserRepository::new(),
            MockTenantRepository::new(),
            MockPluginRepository::new(),
        );

        assert!(
            authz
                .authorize(
                    &session_principal(10),
                    &AccessRequirement::Policy(PluginPolicy::Inherited),
                )
                .await
                .is_ok()
        );

        assert!(
            authz
                .authorize(
                    &session_principal(10),
                    &AccessRequirement::Policy(PluginPolicy::Public),
                )
                .await
                .is_ok()
        );

        assert!(
            authz
                .authorize(
                    &session_principal(10),
                    &AccessRequirement::Policy(PluginPolicy::Membership {
                        users: vec![user_id(10)],
                        groups: vec![],
                    }),
                )
                .await
                .is_ok()
        );

        let mut tenants = MockTenantRepository::new();

        tenants
            .expect_is_user_in_any_group()
            .returning(|_, _, _| Ok(true));

        let authz = service(
            MockUserRepository::new(),
            tenants,
            MockPluginRepository::new(),
        );

        assert!(
            authz
                .authorize(
                    &session_principal(10),
                    &AccessRequirement::Policy(PluginPolicy::Membership {
                        users: vec![user_id(11)],
                        groups: vec![group_id(1)],
                    }),
                )
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn policy_rejects_non_member_user_and_non_member_group() {
        let authz = service(
            MockUserRepository::new(),
            MockTenantRepository::new(),
            MockPluginRepository::new(),
        );

        let result = authz
            .authorize(
                &session_principal(10),
                &AccessRequirement::Policy(PluginPolicy::Membership {
                    users: vec![user_id(11)],
                    groups: vec![],
                }),
            )
            .await;

        assert!(matches!(result, Err(AuthorizationError::Forbidden)));

        let mut tenants = MockTenantRepository::new();

        tenants
            .expect_is_user_in_any_group()
            .returning(|_, _, _| Ok(false));

        let authz = service(
            MockUserRepository::new(),
            tenants,
            MockPluginRepository::new(),
        );

        let result = authz
            .authorize(
                &session_principal(10),
                &AccessRequirement::Policy(PluginPolicy::Membership {
                    users: vec![],
                    groups: vec![group_id(1)],
                }),
            )
            .await;

        assert!(matches!(result, Err(AuthorizationError::Forbidden)));
    }

    #[test]
    fn evaluate_access_checks_ancestors_and_subtrees() {
        let ancestors = vec![
            InstanceAccess {
                id: instance_id(2),
                mode: AccessMode::Inherited,
                member: false,
            },
            InstanceAccess {
                id: instance_id(99),
                mode: AccessMode::Membership,
                member: true,
            },
        ];

        assert!(AuthorizationService::evaluate_access(&ancestors, AccessScope::Ancestors).is_ok());

        let subtree = vec![
            InstanceAccess {
                id: instance_id(2),
                mode: AccessMode::Public,
                member: false,
            },
            InstanceAccess {
                id: instance_id(3),
                mode: AccessMode::Membership,
                member: false,
            },
        ];

        assert!(matches!(
            AuthorizationService::evaluate_access(&subtree, AccessScope::Subtree),
            Err(AuthorizationError::Forbidden)
        ));

        assert!(matches!(
            AuthorizationService::evaluate_access(&[], AccessScope::Subtree),
            Err(AuthorizationError::Forbidden)
        ));
    }
}
