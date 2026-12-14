//! Repository contracts for SQLite and PostgreSQL.

use canopy_server_repositories::{
    oauth::{
        OAuthAccessToken, OAuthAuthorizationCode, OAuthGrant, OAuthGrantId, OAuthRefreshToken,
        OAuthRepository, PendingOAuthAuthorization,
    },
    pending_login::{PendingLogin, PendingLoginRepository},
    plugin::{
        CollectionKey, CompositeKey, JsonObject, NewPluginInstance, PluginIdentity,
        PluginInstanceId, PluginRepository, PluginRepositoryError, Put, RangeKey,
    },
    tenant::{
        AuthConfig, NewTenant, TenantId, TenantOidcConfig, TenantRepository, TenantRepositoryError,
    },
    users::{OIDCInfo, Profile, UserId, UserRepository, UserRepositoryError, UserRole, UserStatus},
};
use canopy_server_repositories_seaorm::{
    SeaOrmOAuthRepository, SeaOrmPendingLoginRepository, SeaOrmPluginRepository,
    SeaOrmTenantRepository, SeaOrmUserRepository, entities::plugin_instance, migrate, validate,
};
use chrono::{Duration, Utc};
use sea_orm::{DatabaseConnection as Db, EntityTrait};
use serde_json::json;
use uuid::Uuid;

fn profile(email: &str) -> Profile {
    Profile {
        display_name: "Alice".into(),
        email: email.into(),
        email_verified: true,
        avatar_url: Some("https://example.test/avatar.png".into()),
    }
}

fn object(value: serde_json::Value) -> JsonObject {
    value.as_object().cloned().expect("JSON object")
}

fn identity(issuer: &str, subject: &str) -> OIDCInfo {
    OIDCInfo {
        issuer: issuer.into(),
        subject: subject.into(),
    }
}

pub async fn migrations_are_idempotent(db: &Db) {
    migrate(db).await.unwrap();
    migrate(db).await.unwrap();
    validate(db).await.unwrap();
}

pub async fn tenant_crud_and_slug_uniqueness(db: &Db) {
    let repo = SeaOrmTenantRepository::new(db.clone());
    let slug = format!("acme-{}", Uuid::new_v4().simple());
    let parsed_slug = slug.parse().unwrap();

    let created = repo
        .create(NewTenant {
            slug: parsed_slug,
            auth: AuthConfig::Disabled,
        })
        .await
        .unwrap();

    assert_eq!(created.slug.as_ref(), slug);
    assert!(matches!(created.auth, AuthConfig::Disabled));
    assert!(created.root_plugin_instance.is_none());

    let conflict = repo
        .create(NewTenant {
            slug: slug.to_uppercase().parse().unwrap(),
            auth: AuthConfig::Disabled,
        })
        .await;

    assert!(matches!(conflict, Err(TenantRepositoryError::SlugConflict)));

    let fetched = repo.get(created.id).await.unwrap().unwrap();
    assert_eq!(fetched.id, created.id);

    let by_slug = repo.get_by_slug(&created.slug).await.unwrap().unwrap();
    assert_eq!(by_slug.id, created.id);

    let oidc = AuthConfig::Oidc(TenantOidcConfig {
        issuer_url: "https://idp.example.test".into(),
        client_id: "canopy".into(),
        client_secret: "secret".into(),
        redirect_uri: "https://canopy.example.test/callback".into(),
        max_age_seconds: Some(300),
    });

    let updated = repo.update_auth_config(created.id, oidc).await.unwrap();
    assert!(matches!(updated.auth, AuthConfig::Oidc(_)));

    let root_id = PluginInstanceId::from(Uuid::new_v4());

    super::seed_instance(db, created.id, root_id).await;

    let updated = repo
        .set_root_plugin_instance(created.id, Some(root_id))
        .await
        .unwrap();

    assert_eq!(updated.root_plugin_instance, Some(root_id));

    let cleared = repo
        .set_root_plugin_instance(created.id, None)
        .await
        .unwrap();

    assert!(cleared.root_plugin_instance.is_none());

    let deleted = repo.delete(created.id).await.unwrap().unwrap();
    assert_eq!(deleted.id, created.id);
    assert!(repo.get(created.id).await.unwrap().is_none());
    assert!(repo.delete(created.id).await.unwrap().is_none());
}

pub async fn user_crud_identities_and_tenant_isolation(db: &Db) {
    let repo = SeaOrmUserRepository::new(db.clone());
    let tenant = TenantId::from(Uuid::new_v4());

    super::seed_tenant(db, tenant).await;
    let other_tenant = TenantId::from(Uuid::new_v4());

    super::seed_tenant(db, other_tenant).await;

    let created = repo
        .create(tenant, profile("Alice@Example.Test"))
        .await
        .unwrap();

    assert_eq!(created.revision, 1);
    assert_eq!(created.status, UserStatus::Active);
    assert_eq!(created.role, UserRole::Member);
    assert_eq!(created.profile.email, "Alice@Example.Test");

    let dup = repo.create(tenant, profile("alice@example.test")).await;

    assert!(matches!(dup, Err(UserRepositoryError::EmailConflict)));

    // Same email in another tenant succeeds.
    let other_user = repo
        .create(other_tenant, profile("alice@example.test"))
        .await
        .unwrap();

    assert!(repo.get(other_tenant, created.id).await.unwrap().is_none());

    assert_eq!(
        repo.find_by_email(tenant, "ALICE@EXAMPLE.TEST")
            .await
            .unwrap()
            .unwrap()
            .id,
        created.id
    );

    let id_info = identity("https://idp.example.test", "sub-1");

    let linked = repo
        .create_identity(tenant, created.id, id_info.clone())
        .await
        .unwrap();

    assert_eq!(linked.user, created.id);

    let after_link = repo.get(tenant, created.id).await.unwrap().unwrap();
    assert_eq!(after_link.revision, 2);

    // Duplicate (issuer, subject) fails.
    assert!(matches!(
        repo.create_identity(tenant, created.id, id_info.clone())
            .await,
        Err(UserRepositoryError::IdentityConflict)
    ));

    // Second subject for same (user, issuer) fails.
    assert!(matches!(
        repo.create_identity(
            tenant,
            created.id,
            identity("https://idp.example.test", "sub-2")
        )
        .await,
        Err(UserRepositoryError::IdentityConflict)
    ));

    // Missing owner fails with NotFound.
    assert!(matches!(
        repo.create_identity(
            tenant,
            Uuid::new_v4().into(),
            identity("https://other.example.test", "sub-3")
        )
        .await,
        Err(UserRepositoryError::NotFound)
    ));

    let found = repo
        .find_by_identity(tenant, &id_info)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(found.id, created.id);

    assert!(
        repo.find_by_identity(other_tenant, &id_info)
            .await
            .unwrap()
            .is_none()
    );

    let updated = repo
        .update_status(tenant, created.id, UserStatus::Inactive)
        .await
        .unwrap();

    assert_eq!(updated.status, UserStatus::Inactive);
    assert_eq!(updated.revision, 3);
    assert_eq!(updated.profile_synced_at, created.profile_synced_at);

    let promoted = repo
        .update_role(tenant, created.id, UserRole::Owner)
        .await
        .unwrap();

    assert_eq!(promoted.revision, 4);
    assert_eq!(promoted.role, UserRole::Owner);

    assert!(matches!(
        repo.update_role(other_tenant, created.id, UserRole::Admin)
            .await,
        Err(UserRepositoryError::NotFound)
    ));

    let mut new_profile = profile("alice-new@example.test");
    new_profile.display_name = "Alice Updated".into();

    let updated = repo
        .update_profile(tenant, created.id, new_profile)
        .await
        .unwrap();

    assert_eq!(updated.revision, 5);
    assert_eq!(updated.role, UserRole::Owner);
    assert_eq!(updated.profile.display_name, "Alice Updated");
    assert_eq!(updated.profile.email, "alice-new@example.test");

    let deleted = repo.delete(tenant, created.id).await.unwrap().unwrap();
    assert_eq!(deleted.id, created.id);
    assert!(repo.get(tenant, created.id).await.unwrap().is_none());

    assert!(
        repo.find_by_identity(tenant, &id_info)
            .await
            .unwrap()
            .is_none()
    );

    // Other tenant's user is untouched.
    assert!(
        repo.get(other_tenant, other_user.id)
            .await
            .unwrap()
            .is_some()
    );
}

pub async fn user_transactions_commit_and_rollback(db: &Db) {
    let repo = SeaOrmUserRepository::new(db.clone());
    let tenant = TenantId::from(Uuid::new_v4());

    super::seed_tenant(db, tenant).await;

    let mut tx = repo.begin_transaction(tenant).await.unwrap();
    let cancelled = tx.create(profile("cancel@example.test")).await.unwrap();

    tx.create_identity(cancelled.id, identity("https://idp.test", "cancel-sub"))
        .await
        .unwrap();

    tx.rollback().await.unwrap();

    assert!(repo.get(tenant, cancelled.id).await.unwrap().is_none());

    let mut tx = repo.begin_transaction(tenant).await.unwrap();
    let committed = tx.create(profile("commit@example.test")).await.unwrap();

    tx.create_identity(committed.id, identity("https://idp.test", "commit-sub"))
        .await
        .unwrap();

    tx.commit().await.unwrap();

    let fetched = repo
        .find_by_identity(tenant, &identity("https://idp.test", "commit-sub"))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(fetched.id, committed.id);
    assert_eq!(fetched.revision, 2);
}

pub async fn pending_login_create_and_consume_once(db: &Db) {
    let repo = SeaOrmPendingLoginRepository::new(db.clone());
    let tenant = TenantId::from(Uuid::new_v4());

    super::seed_tenant(db, tenant).await;
    let other_tenant = TenantId::from(Uuid::new_v4());

    super::seed_tenant(db, other_tenant).await;
    let now = Utc::now();

    let expired = PendingLogin {
        tenant_id: tenant,
        state: format!("expired-{}", Uuid::new_v4()),
        nonce: "n1".into(),
        pkce_verifier: "v1".into(),
        browser_binding_hash: "b1".into(),
        expected_issuer: "https://idp.test".into(),
        oidc_config_hash: "h1".into(),
        redirect_uri: "https://app.test/cb".into(),
        max_age_seconds: None,
        created_at: now - Duration::minutes(10),
        return_path: "/".into(),
        expires_at: now - Duration::minutes(5),
    };

    repo.create(tenant, expired.clone()).await.unwrap();

    let active = PendingLogin {
        tenant_id: tenant,
        state: format!("active-{}", Uuid::new_v4()),
        nonce: "n2".into(),
        pkce_verifier: "v2".into(),
        browser_binding_hash: "b2".into(),
        expected_issuer: "https://idp.test".into(),
        oidc_config_hash: "h2".into(),
        redirect_uri: "https://app.test/cb".into(),
        max_age_seconds: Some(60),
        created_at: now,
        return_path: "/workspace".into(),
        expires_at: now + Duration::minutes(5),
    };

    let created = repo.create(tenant, active.clone()).await.unwrap();
    assert_eq!(created.state, active.state);

    // Expired login was cleaned up on create.
    assert!(
        repo.consume(tenant, &expired.state)
            .await
            .unwrap()
            .is_none()
    );

    // Tenant isolation.
    assert!(
        repo.consume(other_tenant, &active.state)
            .await
            .unwrap()
            .is_none()
    );

    let (first, second) = tokio::join!(
        repo.consume(tenant, &active.state),
        repo.consume(tenant, &active.state),
    );

    let results = [first.unwrap(), second.unwrap()];

    assert_eq!(results.iter().flatten().count(), 1);

    let consumed = results.into_iter().flatten().next().unwrap();

    assert_eq!(consumed.nonce, active.nonce);
    assert_eq!(consumed.max_age_seconds, Some(60));
    assert!(repo.consume(tenant, &active.state).await.unwrap().is_none());
}

pub async fn plugin_instances_cascade_and_transactions(db: &Db) {
    let repo = SeaOrmPluginRepository::new(db.clone());
    let tenant = TenantId::from(Uuid::new_v4());

    super::seed_tenant(db, tenant).await;
    let other_tenant = TenantId::from(Uuid::new_v4());

    super::seed_tenant(db, other_tenant).await;

    let create_inst = |t: TenantId, parent: Option<PluginInstanceId>| {
        let repo = &repo;

        async move {
            repo.create_instance(
                t,
                super::actor(),
                NewPluginInstance {
                    plugin: PluginIdentity {
                        name: "example/plugin".parse().unwrap(),
                        version: "1.0.0".parse().unwrap(),
                    },
                    parent,
                    metadata: JsonObject::new(),
                    config: object(json!({"ok": true})),
                },
            )
            .await
            .unwrap()
        }
    };

    let ancestor = create_inst(tenant, None).await;
    let parent = create_inst(tenant, Some(ancestor.id)).await;
    let sibling = create_inst(tenant, Some(ancestor.id)).await;
    let child = create_inst(tenant, Some(parent.id)).await;
    let grandchild = create_inst(tenant, Some(child.id)).await;
    super::seed_instance(db, other_tenant, parent.id).await;

    let other_child = create_inst(other_tenant, Some(parent.id)).await;

    let key = CompositeKey {
        collection_key: CollectionKey::new("items").unwrap(),
        range_key: Some(RangeKey::new("k1").unwrap()),
    };

    repo.put_object(
        tenant,
        grandchild.id,
        super::actor(),
        Put {
            key: key.clone(),
            value: json!({"nested": true}),
        },
    )
    .await
    .unwrap();

    let deleted = repo
        .delete_instance(tenant, parent.id)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(deleted.id, parent.id);

    for id in [parent.id, child.id, grandchild.id] {
        assert!(repo.get_instance(tenant, id).await.unwrap().is_none());
    }

    assert!(
        repo.get_object(tenant, grandchild.id, key.clone())
            .await
            .unwrap()
            .is_none()
    );

    for id in [ancestor.id, sibling.id] {
        assert!(repo.get_instance(tenant, id).await.unwrap().is_some());
    }

    assert!(
        repo.get_instance(other_tenant, other_child.id)
            .await
            .unwrap()
            .is_some()
    );

    // Transaction rollback and commit spanning instances and objects.
    let mut tx = repo
        .begin_transaction(tenant, super::actor())
        .await
        .unwrap();

    let rolled_back = tx
        .create_instance(NewPluginInstance {
            plugin: PluginIdentity {
                name: "example/tx".parse().unwrap(),
                version: "1.0.0".parse().unwrap(),
            },
            parent: None,
            metadata: JsonObject::new(),
            config: JsonObject::new(),
        })
        .await
        .unwrap();

    tx.put_object(
        rolled_back.id,
        Put {
            key: key.clone(),
            value: json!({"tx": "cancel"}),
        },
    )
    .await
    .unwrap();

    tx.rollback().await.unwrap();

    assert!(
        repo.get_instance(tenant, rolled_back.id)
            .await
            .unwrap()
            .is_none()
    );

    assert!(
        repo.get_object(tenant, rolled_back.id, key.clone())
            .await
            .unwrap()
            .is_none()
    );

    let mut tx = repo
        .begin_transaction(tenant, super::actor())
        .await
        .unwrap();

    let committed = tx
        .create_instance(NewPluginInstance {
            plugin: PluginIdentity {
                name: "example/tx".parse().unwrap(),
                version: "1.0.0".parse().unwrap(),
            },
            parent: None,
            metadata: JsonObject::new(),
            config: JsonObject::new(),
        })
        .await
        .unwrap();

    tx.put_object(
        committed.id,
        Put {
            key: key.clone(),
            value: json!({"tx": "commit"}),
        },
    )
    .await
    .unwrap();

    tx.commit().await.unwrap();

    assert!(
        repo.get_instance(tenant, committed.id)
            .await
            .unwrap()
            .is_some()
    );

    assert!(
        repo.get_object(tenant, committed.id, key)
            .await
            .unwrap()
            .is_some()
    );
}

pub async fn instance_config_and_metadata_patches(db: &Db) {
    let repo = SeaOrmPluginRepository::new(db.clone());
    let tenant = TenantId::from(Uuid::new_v4());

    super::seed_tenant(db, tenant).await;

    let create = |parent: Option<PluginInstanceId>| {
        let repo = &repo;

        async move {
            repo.create_instance(
                tenant,
                super::actor(),
                NewPluginInstance {
                    plugin: PluginIdentity {
                        name: "example/plugin".parse().unwrap(),
                        version: "1.0.0".parse().unwrap(),
                    },
                    parent,
                    metadata: JsonObject::new(),
                    config: object(json!({ "theme": "dark" })),
                },
            )
            .await
            .unwrap()
        }
    };

    let root = create(None).await;
    let child = create(Some(root.id)).await;

    // Metadata starts empty and both actor columns record the creating user.
    assert_eq!(root.metadata, JsonObject::new());
    assert_eq!(root.created_by, super::actor());
    assert_eq!(root.updated_by, super::actor());
    assert_eq!(root.updated_at, root.created_at);

    let editor: UserId = Uuid::from_u128(77).into();

    // A metadata patch merges recursively and records the acting user.
    let labelled = repo
        .update_metadata(
            tenant,
            editor,
            root.id,
            object(json!({ "label": "Root", "limits": { "max": 10 } })),
        )
        .await
        .unwrap();

    assert_eq!(
        labelled.metadata,
        object(json!({ "label": "Root", "limits": { "max": 10 } }))
    );

    assert_eq!(labelled.config, object(json!({ "theme": "dark" })));
    assert_eq!(labelled.created_by, super::actor());
    assert_eq!(labelled.updated_by, editor);
    assert!(labelled.updated_at > root.updated_at);

    // A second patch preserves existing nested keys.
    let nested = repo
        .update_metadata(
            tenant,
            editor,
            root.id,
            object(json!({ "limits": { "min": 1 } })),
        )
        .await
        .unwrap();

    assert_eq!(
        nested.metadata,
        object(json!({ "label": "Root", "limits": { "max": 10, "min": 1 } }))
    );

    // A null patch value deletes the key.
    let removed = repo
        .update_metadata(tenant, editor, root.id, object(json!({ "label": null })))
        .await
        .unwrap();

    assert_eq!(
        removed.metadata,
        object(json!({ "limits": { "max": 10, "min": 1 } }))
    );

    // Config patches merge and leave metadata alone.
    let configured = repo
        .update_config(tenant, editor, child.id, object(json!({ "enabled": true })))
        .await
        .unwrap();

    assert_eq!(
        configured.config,
        object(json!({ "theme": "dark", "enabled": true }))
    );

    assert_eq!(configured.metadata, JsonObject::new());
    assert_eq!(configured.created_by, root.created_by);
    assert_eq!(configured.updated_by, editor);
    assert!(configured.updated_at > child.updated_at);

    // A later config patch preserves the creating actor.
    let patched = repo
        .update_config(
            tenant,
            editor,
            child.id,
            object(json!({ "enabled": false })),
        )
        .await
        .unwrap();

    assert_eq!(
        patched.config,
        object(json!({ "theme": "dark", "enabled": false }))
    );
    assert_eq!(patched.created_by, root.created_by);
    assert_eq!(patched.updated_by, editor);

    // Unknown instances are not found.
    let unknown = PluginInstanceId::from(Uuid::new_v4());

    assert!(matches!(
        repo.update_metadata(tenant, editor, unknown, JsonObject::new())
            .await,
        Err(PluginRepositoryError::NotFound)
    ));

    assert!(matches!(
        repo.update_config(tenant, editor, unknown, JsonObject::new())
            .await,
        Err(PluginRepositoryError::NotFound)
    ));
}

pub async fn actor_metadata_and_dropped_transactions(db: &Db) {
    let repo = SeaOrmPluginRepository::new(db.clone());
    let tenant = TenantId::from(Uuid::new_v4());
    let instance_id = PluginInstanceId::from(Uuid::new_v4());
    let creator = super::actor();
    let editor = Uuid::from_u128(6).into();

    super::seed_instance(db, tenant, instance_id).await;

    let key = CompositeKey::new(CollectionKey::new("actors").unwrap(), None);

    let initial = repo
        .put_object(
            tenant,
            instance_id,
            creator,
            Put {
                key: key.clone(),
                value: json!({"created_by": editor, "updated_by": editor}),
            },
        )
        .await
        .unwrap();

    assert_eq!(initial.created_by, creator);
    assert_eq!(initial.updated_by, creator);

    let mut tx = repo.begin_transaction(tenant, editor).await.unwrap();

    let updated = tx
        .put_object(
            instance_id,
            Put {
                key: key.clone(),
                value: json!({"created_by": creator, "updated_by": creator}),
            },
        )
        .await
        .unwrap();

    assert_eq!(updated.created_by, creator);
    assert_eq!(updated.updated_by, editor);
    assert_eq!(updated.revision, initial.revision + 1);
    assert_eq!(updated.created_at, initial.created_at);

    tx.commit().await.unwrap();

    let fetched = repo
        .get_object(tenant, instance_id, key.clone())
        .await
        .unwrap()
        .unwrap();

    assert_eq!(fetched, updated);

    let mut tx = repo.begin_transaction(tenant, creator).await.unwrap();

    tx.put_object(
        instance_id,
        Put {
            key: key.clone(),
            value: json!("discarded"),
        },
    )
    .await
    .unwrap();

    drop(tx);

    let fetched = repo
        .get_object(tenant, instance_id, key)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(fetched, updated);
}

pub async fn foreign_keys_and_direct_cascades(db: &Db) {
    let repo = SeaOrmPluginRepository::new(db.clone());
    let tenants = SeaOrmTenantRepository::new(db.clone());
    let tenant = TenantId::from(Uuid::new_v4());
    let other_tenant = TenantId::from(Uuid::new_v4());
    let root = PluginInstanceId::from(Uuid::new_v4());

    super::seed_instance(db, tenant, root).await;
    super::seed_tenant(db, other_tenant).await;

    let instance = NewPluginInstance {
        plugin: PluginIdentity {
            name: "example/child".parse().unwrap(),
            version: "1.0.0".parse().unwrap(),
        },
        parent: Some(root),
        metadata: JsonObject::new(),
        config: JsonObject::new(),
    };

    assert!(
        repo.create_instance(other_tenant, super::actor(), instance.clone())
            .await
            .is_err()
    );

    let child = repo
        .create_instance(tenant, super::actor(), instance)
        .await
        .unwrap();

    assert_eq!(child.created_by, super::actor());
    assert_eq!(child.updated_by, super::actor());

    assert!(
        tenants
            .set_root_plugin_instance(other_tenant, Some(child.id))
            .await
            .is_err()
    );

    tenants
        .set_root_plugin_instance(tenant, Some(child.id))
        .await
        .unwrap();

    let key = CompositeKey::new(CollectionKey::new("cascade").unwrap(), None);

    repo.put_object(
        tenant,
        child.id,
        super::actor(),
        Put {
            key: key.clone(),
            value: json!(true),
        },
    )
    .await
    .unwrap();

    assert!(
        repo.put_object(
            other_tenant,
            child.id,
            super::actor(),
            Put {
                key: key.clone(),
                value: json!(true)
            }
        )
        .await
        .is_err()
    );

    plugin_instance::Entity::delete_by_id((tenant.into(), root.into()))
        .exec(db)
        .await
        .unwrap();

    assert!(repo.get_instance(tenant, child.id).await.unwrap().is_none());

    assert!(
        repo.get_object(tenant, child.id, key)
            .await
            .unwrap()
            .is_none()
    );

    assert!(
        tenants
            .get(tenant)
            .await
            .unwrap()
            .unwrap()
            .root_plugin_instance
            .is_none()
    );
}

pub async fn plugin_access(db: &Db) {
    use canopy_server_repositories::{
        plugin::{AccessMode, AccessScope, ChildQuery, PluginPolicy},
        tenant::NewUserGroup,
    };

    let tenant = TenantId::from(Uuid::new_v4());
    let other = TenantId::from(Uuid::new_v4());
    let users = SeaOrmUserRepository::new(db.clone());
    let tenants = SeaOrmTenantRepository::new(db.clone());
    let repo = SeaOrmPluginRepository::new(db.clone());

    super::seed_tenant(db, tenant).await;
    super::seed_tenant(db, other).await;

    let alice = users
        .create(tenant, profile("alice@example.com"))
        .await
        .unwrap()
        .id;

    let bob = users
        .create(tenant, profile("bob@example.com"))
        .await
        .unwrap()
        .id;

    let eve = users
        .create(other, profile("eve@example.com"))
        .await
        .unwrap()
        .id;

    let instance = |parent, version: &str| NewPluginInstance {
        plugin: PluginIdentity::new("canopy/todo".parse().unwrap(), version.parse().unwrap()),
        parent,
        config: JsonObject::new(),
        metadata: object(json!({"title": "Roadmap"})),
    };

    let root = repo
        .create_instance(tenant, alice, instance(None, "1"))
        .await
        .unwrap();

    let child = repo
        .create_instance(tenant, alice, instance(Some(root.id), "1"))
        .await
        .unwrap();

    let sibling = repo
        .create_instance(tenant, alice, instance(Some(root.id), "2"))
        .await
        .unwrap();

    let grandchild = repo
        .create_instance(tenant, alice, instance(Some(child.id), "1"))
        .await
        .unwrap();

    assert!(
        repo.access_path(tenant, super::actor(), root.id)
            .await
            .unwrap()
            .is_empty()
    );

    assert!(
        repo.access_path(other, eve, root.id)
            .await
            .unwrap()
            .is_empty()
    );

    assert!(
        repo.access_path(tenant, eve, root.id)
            .await
            .unwrap()
            .is_empty()
    );

    let group = |users| NewUserGroup {
        name: "Team".into(),
        users,
    };

    let team = tenants
        .create_group(tenant, alice, group(vec![bob]))
        .await
        .unwrap()
        .id;

    assert_eq!(
        tenants
            .get_group(tenant, team)
            .await
            .unwrap()
            .unwrap()
            .users,
        vec![bob]
    );

    assert_eq!(tenants.list_groups(tenant).await.unwrap().len(), 1);

    assert!(
        tenants
            .is_user_in_any_group(tenant, bob, &[team])
            .await
            .unwrap()
    );

    assert!(
        !tenants
            .is_user_in_any_group(tenant, alice, &[team])
            .await
            .unwrap()
    );

    let mut tx = repo.begin_transaction(tenant, alice).await.unwrap();

    tx.update_access_policy(
        child.id,
        PluginPolicy::Membership {
            users: vec![],
            groups: vec![team],
        },
    )
    .await
    .unwrap();

    tx.update_access_policy(
        sibling.id,
        PluginPolicy::Membership {
            users: vec![bob],
            groups: vec![],
        },
    )
    .await
    .unwrap();

    tx.commit().await.unwrap();

    let path = repo.access_path(tenant, bob, grandchild.id).await.unwrap();

    assert_eq!(path.len(), 2);
    assert!(path.iter().any(|a| a.id == child.id && a.member));

    let mut tx = repo.begin_transaction(tenant, bob).await.unwrap();

    assert_eq!(
        tx.effective_policy(grandchild.id).await.unwrap(),
        PluginPolicy::Membership {
            users: vec![],
            groups: vec![team],
        }
    );

    assert_eq!(
        tx.effective_policy(root.id).await.unwrap(),
        PluginPolicy::Public
    );

    let page_limit = std::num::NonZeroU16::new(50).unwrap();

    let children = tx
        .list_children(
            root.id,
            ChildQuery {
                plugin: Some(child.identity.clone()),
                after: None,
                limit: page_limit,
            },
        )
        .await
        .unwrap();

    assert_eq!(children.children.len(), 1);
    assert_eq!(children.children[0].metadata["title"], "Roadmap");
    assert_eq!(children.children[0].id, child.id);
    assert!(children.next.is_none());

    let all = tx
        .list_children(
            root.id,
            ChildQuery {
                plugin: None,
                after: None,
                limit: page_limit,
            },
        )
        .await
        .unwrap();

    assert_eq!(all.children.len(), 2);

    let subtree = tx.access(root.id, AccessScope::Subtree).await.unwrap();

    assert_eq!(subtree.len(), 4);

    tx.commit().await.unwrap();

    tenants
        .update_group(tenant, team, group(vec![]))
        .await
        .unwrap();

    assert!(
        !tenants
            .is_user_in_any_group(tenant, bob, &[team])
            .await
            .unwrap()
    );

    let path = repo.access_path(tenant, bob, child.id).await.unwrap();

    assert_eq!(path.len(), 1);
    assert!(!path[0].member);

    let mut tx = repo.begin_transaction(tenant, alice).await.unwrap();

    tx.update_access_policy(child.id, PluginPolicy::Inherited)
        .await
        .unwrap();

    tx.commit().await.unwrap();

    let path = repo.access_path(tenant, bob, grandchild.id).await.unwrap();

    assert_eq!(path.len(), 3);

    assert!(
        path.iter()
            .any(|a| a.id == root.id && a.mode == AccessMode::Public && !a.member)
    );

    let mut tx = repo.begin_transaction(tenant, alice).await.unwrap();

    assert!(
        tx.update_access_policy(
            sibling.id,
            PluginPolicy::Membership {
                users: vec![eve],
                groups: vec![],
            }
        )
        .await
        .is_err()
    );

    tx.rollback().await.unwrap();

    assert!(repo.access_path(tenant, bob, sibling.id).await.unwrap()[0].member);
}

pub async fn child_pages(db: &Db) {
    use std::num::NonZeroU16;

    use canopy_server_repositories::plugin::{ChildQuery, PluginPolicy, PluginRepositoryError};
    use sea_orm::{ColumnTrait, QueryFilter, sea_query::Expr};

    let max_page_size = NonZeroU16::new(3).unwrap();
    let tenant = TenantId::from(Uuid::new_v4());
    let users = SeaOrmUserRepository::new(db.clone());
    let repo = SeaOrmPluginRepository::new(db.clone()).with_max_page_size(max_page_size);

    super::seed_tenant(db, tenant).await;

    let alice = users
        .create(tenant, profile("alice@example.com"))
        .await
        .unwrap()
        .id;

    let bob = users
        .create(tenant, profile("bob@example.com"))
        .await
        .unwrap()
        .id;

    let root = PluginInstanceId::from(Uuid::new_v4());

    super::seed_instance(db, tenant, root).await;

    let mut tx = repo.begin_transaction(tenant, alice).await.unwrap();
    let mut ids = Vec::new();

    for _ in 0..max_page_size.get() + 3 {
        let child = tx
            .create_instance(NewPluginInstance {
                plugin: PluginIdentity::new("example/item".parse().unwrap(), "1".parse().unwrap()),
                parent: Some(root),
                metadata: JsonObject::new(),
                config: JsonObject::new(),
            })
            .await
            .unwrap();

        ids.push(child.id);
    }

    ids.sort();

    for hidden in [ids[0], ids[2]] {
        tx.update_access_policy(
            hidden,
            PluginPolicy::Membership {
                users: vec![alice],
                groups: vec![],
            },
        )
        .await
        .unwrap();
    }

    tx.commit().await.unwrap();

    plugin_instance::Entity::update_many()
        .filter(plugin_instance::Column::TenantId.eq(Uuid::from(tenant)))
        .col_expr(plugin_instance::Column::CreatedAt, Expr::val(Utc::now()))
        .exec(db)
        .await
        .unwrap();

    let mut tx = repo.begin_transaction(tenant, bob).await.unwrap();

    let too_large = tx
        .list_children(
            root,
            ChildQuery {
                plugin: None,
                after: None,
                limit: NonZeroU16::new(max_page_size.get() + 1).unwrap(),
            },
        )
        .await;

    assert!(matches!(
        too_large,
        Err(PluginRepositoryError::InvalidRequest(_))
    ));

    let mut query = ChildQuery {
        plugin: None,
        after: None,
        limit: max_page_size,
    };

    let first = tx.list_children(root, query.clone()).await.unwrap();

    assert_eq!(first.children.len(), usize::from(max_page_size.get()));
    assert_eq!(first.children[0].id, ids[1]);
    assert_eq!(first.children[1].id, ids[3]);
    assert_eq!(first.next.unwrap().id, first.children.last().unwrap().id);

    query.after = first.next;

    tx.commit().await.unwrap();

    repo.delete_instance(tenant, first.next.unwrap().id)
        .await
        .unwrap();

    let mut tx = repo.begin_transaction(tenant, bob).await.unwrap();
    let last = tx.list_children(root, query).await.unwrap();

    assert_eq!(last.children.len(), 1);
    assert_eq!(last.children[0].id, *ids.last().unwrap());
    assert!(last.next.is_none());

    tx.commit().await.unwrap();

    users
        .update_status(tenant, bob, UserStatus::Inactive)
        .await
        .unwrap();

    let mut tx = repo.begin_transaction(tenant, bob).await.unwrap();

    let inactive = tx
        .list_children(
            root,
            ChildQuery {
                plugin: None,
                after: None,
                limit: max_page_size,
            },
        )
        .await
        .unwrap();

    assert!(inactive.children.is_empty());
    assert!(inactive.next.is_none());
}

pub async fn access_cascades(db: &Db) {
    use canopy_server_repositories::{plugin::PluginPolicy, tenant::NewUserGroup};
    use canopy_server_repositories_seaorm::entities::{
        plugin_group, plugin_user, user_group, user_group_member,
    };

    let tenant = TenantId::from(Uuid::new_v4());
    let users = SeaOrmUserRepository::new(db.clone());
    let tenants = SeaOrmTenantRepository::new(db.clone());
    let repo = SeaOrmPluginRepository::new(db.clone());

    super::seed_tenant(db, tenant).await;

    let alice = users
        .create(tenant, profile("alice@example.com"))
        .await
        .unwrap()
        .id;

    let bob = users
        .create(tenant, profile("bob@example.com"))
        .await
        .unwrap()
        .id;

    let root = PluginInstanceId::from(Uuid::new_v4());

    super::seed_instance(db, tenant, root).await;

    let first = repo
        .create_instance(
            tenant,
            alice,
            NewPluginInstance {
                plugin: PluginIdentity::new("canopy/todo".parse().unwrap(), "1".parse().unwrap()),
                parent: Some(root),
                config: JsonObject::new(),
                metadata: JsonObject::new(),
            },
        )
        .await
        .unwrap()
        .id;

    let second = repo
        .create_instance(
            tenant,
            alice,
            NewPluginInstance {
                plugin: PluginIdentity::new("canopy/todo".parse().unwrap(), "1".parse().unwrap()),
                parent: Some(root),
                config: JsonObject::new(),
                metadata: JsonObject::new(),
            },
        )
        .await
        .unwrap()
        .id;

    let group = tenants
        .create_group(
            tenant,
            alice,
            NewUserGroup {
                name: "Team".into(),
                users: vec![alice, bob, bob],
            },
        )
        .await
        .unwrap()
        .id;

    let mut tx = repo.begin_transaction(tenant, alice).await.unwrap();

    for id in [first, second] {
        tx.update_access_policy(
            id,
            PluginPolicy::Membership {
                users: vec![bob, bob],
                groups: vec![group, group],
            },
        )
        .await
        .unwrap();
    }

    tx.commit().await.unwrap();

    let tenant_id = Uuid::from(tenant);
    let group_id = Uuid::from(group);
    let user_id = Uuid::from(bob);

    let grants = async |id: PluginInstanceId| {
        let instance_id = Uuid::from(id);

        let direct = plugin_user::Entity::find_by_id((tenant_id, instance_id, user_id))
            .one(db)
            .await
            .unwrap();

        let shared = plugin_group::Entity::find_by_id((tenant_id, instance_id, group_id))
            .one(db)
            .await
            .unwrap();

        (direct.is_some(), shared.is_some())
    };

    let membership = async |user: UserId| {
        user_group_member::Entity::find_by_id((tenant_id, group_id, user.into()))
            .one(db)
            .await
            .unwrap()
            .is_some()
    };

    assert_eq!(grants(first).await, (true, true));
    assert!(membership(bob).await);

    repo.delete_instance(tenant, first).await.unwrap();

    assert_eq!(grants(first).await, (false, false));
    assert_eq!(grants(second).await, (true, true));

    users.delete(tenant, bob).await.unwrap();

    assert_eq!(grants(second).await, (false, true));
    assert!(!membership(bob).await);
    assert!(membership(alice).await);

    users.delete(tenant, alice).await.unwrap();

    assert_eq!(grants(second).await, (false, true));
    assert!(!membership(alice).await);

    assert!(
        user_group::Entity::find_by_id((tenant_id, group_id))
            .one(db)
            .await
            .unwrap()
            .is_some()
    );

    tenants.delete(tenant).await.unwrap();

    assert_eq!(grants(second).await, (false, false));

    assert!(
        user_group::Entity::find_by_id((tenant_id, group_id))
            .one(db)
            .await
            .unwrap()
            .is_none()
    );
}

pub async fn oauth_repository_contract(db: &Db) {
    let tenants = SeaOrmTenantRepository::new(db.clone());
    let users = SeaOrmUserRepository::new(db.clone());
    let oauth = SeaOrmOAuthRepository::new(db.clone());

    let tenant = tenants
        .create(NewTenant {
            slug: format!("oauth-{}", Uuid::new_v4().simple())
                .parse()
                .unwrap(),
            auth: AuthConfig::Disabled,
        })
        .await
        .unwrap();

    let user = users
        .create(tenant.id, profile("oauth-user@example.test"))
        .await
        .unwrap();

    let now = Utc::now();
    let session_id = Uuid::new_v4();

    // 1. Pending authorization creation, account binding, and single-use consumption.
    let pending_id = Uuid::new_v4();

    let pending = PendingOAuthAuthorization {
        id: pending_id,
        client_id: "https://client.example/oauth/client.json".into(),
        client_name: "Test Client".into(),
        redirect_uri: "http://127.0.0.1:45678/callback".into(),
        state: Some("state-1".into()),
        code_challenge: "a".repeat(43),
        resource: "https://canopy.example/mcp".into(),
        scopes: vec!["mcp:access".into()],
        browser_binding_hash: "binding-hash".into(),
        reviewed_tenant_id: None,
        reviewed_user_id: None,
        reviewed_session_id: None,
        created_at: now,
        expires_at: now + Duration::minutes(10),
    };

    oauth.create_pending_authorization(pending).await.unwrap();

    assert!(
        oauth
            .bind_pending_authorization_account(pending_id, tenant.id, user.id, session_id)
            .await
            .unwrap()
    );

    let bound = oauth
        .get_pending_authorization(pending_id)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(bound.reviewed_tenant_id, Some(tenant.id));
    assert_eq!(bound.reviewed_user_id, Some(user.id));
    assert_eq!(bound.reviewed_session_id, Some(session_id));

    assert!(
        oauth
            .delete_pending_authorization(pending_id)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        oauth
            .delete_pending_authorization(pending_id)
            .await
            .unwrap()
            .is_none()
    );

    // 2. Transactional code redemption, single-use mark_authorization_code_redeemed, and rollback.
    let code_hash = format!("code-hash-{}", Uuid::new_v4());

    let code = OAuthAuthorizationCode {
        code_hash: code_hash.clone(),
        tenant_id: tenant.id,
        user_id: user.id,
        client_id: "https://client.example/oauth/client.json".into(),
        client_name: "Test Client".into(),
        redirect_uri: "http://127.0.0.1:45678/callback".into(),
        code_challenge: "a".repeat(43),
        resource: "https://canopy.example/mcp".into(),
        scopes: vec!["mcp:access".into()],
        created_at: now,
        expires_at: now + Duration::seconds(60),
        redeemed_at: None,
        grant_id: None,
    };

    oauth.create_authorization_code(code).await.unwrap();

    let grant_id = OAuthGrantId::new();
    let access_hash = format!("access-{}", Uuid::new_v4());
    let refresh_hash = format!("refresh-{}", Uuid::new_v4());

    let grant = OAuthGrant {
        id: grant_id,
        tenant_id: tenant.id,
        user_id: user.id,
        client_id: "https://client.example/oauth/client.json".into(),
        client_name: "Test Client".into(),
        resource: "https://canopy.example/mcp".into(),
        scopes: vec!["mcp:access".into()],
        created_at: now,
        last_used_at: Some(now),
        revoked_at: None,
    };

    let access = OAuthAccessToken {
        id: Uuid::new_v4(),
        grant_id,
        token_hash: access_hash.clone(),
        scopes: vec!["mcp:access".into()],
        created_at: now,
        expires_at: now + Duration::minutes(15),
    };

    let refresh_id = Uuid::new_v4();

    let refresh = OAuthRefreshToken {
        id: refresh_id,
        grant_id,
        token_hash: refresh_hash.clone(),
        created_at: now,
        expires_at: now + Duration::days(30),
        used_at: None,
    };

    // Rolled-back transaction leaves no persisted rows.
    let mut rolled_back_tx = oauth.begin_transaction().await.unwrap();
    rolled_back_tx.create_grant(grant.clone()).await.unwrap();
    rolled_back_tx.rollback().await.unwrap();

    assert!(
        oauth
            .list_active_grants(tenant.id, user.id)
            .await
            .unwrap()
            .is_empty()
    );

    // Committed transaction persists grant, marks code redeemed once, and stores tokens.
    let mut tx = oauth.begin_transaction().await.unwrap();

    assert!(
        tx.find_authorization_code(&code_hash)
            .await
            .unwrap()
            .is_some()
    );

    tx.create_grant(grant).await.unwrap();

    assert!(
        tx.mark_authorization_code_redeemed(&code_hash, now, grant_id)
            .await
            .unwrap()
    );
    assert!(
        !tx.mark_authorization_code_redeemed(&code_hash, now, grant_id)
            .await
            .unwrap()
    );

    tx.create_access_token(access).await.unwrap();
    tx.create_refresh_token(refresh).await.unwrap();
    tx.commit().await.unwrap();

    let (found_access, found_grant) = oauth
        .find_access_token_by_hash(&access_hash)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(found_access.grant_id, grant_id);
    assert_eq!(found_grant.id, grant_id);
    assert!(found_grant.revoked_at.is_none());

    // 3. Conditional mark_refresh_token_used and grant revocation inside a transaction.
    let mut refresh_tx = oauth.begin_transaction().await.unwrap();

    let (found_refresh, _) = refresh_tx
        .find_refresh_token_by_hash(&refresh_hash)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(found_refresh.id, refresh_id);
    assert!(
        refresh_tx
            .mark_refresh_token_used(refresh_id, now)
            .await
            .unwrap()
    );
    assert!(
        !refresh_tx
            .mark_refresh_token_used(refresh_id, now)
            .await
            .unwrap()
    );
    assert!(refresh_tx.revoke_grant(grant_id, now).await.unwrap());
    assert!(!refresh_tx.revoke_grant(grant_id, now).await.unwrap());

    refresh_tx.commit().await.unwrap();

    let (_, revoked_grant) = oauth
        .find_access_token_by_hash(&access_hash)
        .await
        .unwrap()
        .unwrap();

    assert!(revoked_grant.revoked_at.is_some());
    assert!(
        oauth
            .list_active_grants(tenant.id, user.id)
            .await
            .unwrap()
            .is_empty()
    );
}
