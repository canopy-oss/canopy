//! Repository contracts for SQLite and PostgreSQL.

use canopy_server_repositories::{
    oauth::{PendingOAuthAuthorization, PendingOAuthAuthorizationRepository},
    pending_login::{PendingLogin, PendingLoginRepository},
    plugin::{
        CollectionKey, CompositeKey, JsonObject, NewPluginInstance, PluginInstanceId, PluginName,
        PluginRepository, PluginRepositoryError, Put, RangeKey,
    },
    tenant::{
        AuthConfig, NewTenant, TenantId, TenantOidcConfig, TenantRepository, TenantRepositoryError,
    },
    users::{
        AgentDetails, HumanDetails, NewUser, OIDCInfo, UserDetails, UserDetailsPatch, UserId,
        UserPatch, UserRepository, UserRepositoryError, UserRole, UserStatus,
    },
};
use canopy_server_repositories_seaorm::{
    SeaOrmPendingLoginRepository, SeaOrmPendingOAuthAuthorizationRepository,
    SeaOrmPluginRepository, SeaOrmTenantRepository, SeaOrmUserRepository,
    entities::plugin_instance, migrate, validate,
};
use chrono::{Duration, Utc};
use sea_orm::{DatabaseConnection as Db, EntityTrait};
use serde_json::json;
use uuid::Uuid;

fn human_details(email: &str) -> HumanDetails {
    HumanDetails {
        email: email.into(),
        email_verified: true,
    }
}

fn human_user(email: &str) -> NewUser {
    NewUser {
        display_name: "Alice".into(),
        role: UserRole::Member,
        details: UserDetails::Human(human_details(email)),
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
    let parsed_slug: canopy_server_repositories::tenant::TenantSlug = slug.parse().unwrap();

    // Committing without setting a root plugin instance must fail and roll back the tenant row.
    let incomplete_tx = repo
        .begin_create(NewTenant {
            slug: parsed_slug.clone(),
            auth: AuthConfig::Disabled,
        })
        .await
        .unwrap();

    assert!(incomplete_tx.commit().await.is_err());
    assert!(repo.get_by_slug(&parsed_slug).await.unwrap().is_none());

    // Dropping a creation transaction without committing rolls back the tenant row.
    {
        let mut dropped_tx = repo
            .begin_create(NewTenant {
                slug: parsed_slug.clone(),
                auth: AuthConfig::Disabled,
            })
            .await
            .unwrap();

        let non_root = dropped_tx
            .set_root_plugin_instance(
                Uuid::nil().into(),
                NewPluginInstance {
                    plugin: "@canopy/plugin-workspace".parse().unwrap(),
                    parent: Some(PluginInstanceId::from(Uuid::new_v4())),
                    config: JsonObject::new(),
                    metadata: JsonObject::new(),
                },
            )
            .await;

        assert!(non_root.is_err());
    }

    assert!(repo.get_by_slug(&parsed_slug).await.unwrap().is_none());

    let mut tx = repo
        .begin_create(NewTenant {
            slug: parsed_slug,
            auth: AuthConfig::Disabled,
        })
        .await
        .unwrap();

    let initial_root = tx
        .set_root_plugin_instance(
            Uuid::nil().into(),
            NewPluginInstance {
                plugin: "@canopy/plugin-workspace".parse().unwrap(),
                parent: None,
                config: JsonObject::new(),
                metadata: JsonObject::new(),
            },
        )
        .await
        .unwrap();

    let created = tx.commit().await.unwrap();

    assert_eq!(created.slug.as_ref(), slug);
    assert!(matches!(created.auth, AuthConfig::Disabled));
    assert_eq!(created.root_plugin_instance, initial_root.id);

    let conflict = repo
        .begin_create(NewTenant {
            slug: slug.to_uppercase().parse().unwrap(),
            auth: AuthConfig::Disabled,
        })
        .await;

    assert!(matches!(conflict, Err(TenantRepositoryError::SlugConflict)));

    let fetched = repo.get(created.id).await.unwrap().unwrap();
    assert_eq!(fetched.id, created.id);
    assert_eq!(fetched.root_plugin_instance, initial_root.id);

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
        .set_root_plugin_instance(created.id, root_id)
        .await
        .unwrap();

    assert_eq!(updated.root_plugin_instance, root_id);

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
        .create(tenant, human_user("Alice@Example.Test"))
        .await
        .unwrap();

    assert_eq!(created.revision, 1);
    assert_eq!(created.status, UserStatus::Active);
    assert_eq!(created.role, UserRole::Member);
    assert_eq!(created.email(), Some("Alice@Example.Test"));

    let dup = repo.create(tenant, human_user("alice@example.test")).await;

    assert!(matches!(dup, Err(UserRepositoryError::EmailConflict)));

    // Same email in another tenant succeeds.
    let other_user = repo
        .create(other_tenant, human_user("alice@example.test"))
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
        .update(
            tenant,
            created.id,
            UserPatch {
                status: Some(UserStatus::Inactive),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(updated.status, UserStatus::Inactive);
    assert_eq!(updated.revision, 3);
    assert_eq!(updated.details, created.details);

    let promoted = repo
        .update(
            tenant,
            created.id,
            UserPatch {
                role: Some(UserRole::Owner),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(promoted.revision, 4);
    assert_eq!(promoted.role, UserRole::Owner);

    assert!(matches!(
        repo.update(
            other_tenant,
            created.id,
            UserPatch {
                role: Some(UserRole::Admin),
                ..Default::default()
            },
        )
        .await,
        Err(UserRepositoryError::NotFound)
    ));

    let updated = repo
        .update(
            tenant,
            created.id,
            UserPatch {
                display_name: Some("Alice Updated".into()),
                details: Some(UserDetailsPatch::Human(human_details(
                    "alice-new@example.test",
                ))),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(updated.revision, 5);
    assert_eq!(updated.role, UserRole::Owner);
    assert_eq!(updated.display_name, "Alice Updated");
    assert_eq!(updated.email(), Some("alice-new@example.test"));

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

    let cancelled = tx.create(human_user("cancel@example.test")).await.unwrap();

    tx.create_identity(cancelled.id, identity("https://idp.test", "cancel-sub"))
        .await
        .unwrap();

    tx.rollback().await.unwrap();

    assert!(repo.get(tenant, cancelled.id).await.unwrap().is_none());

    let mut tx = repo.begin_transaction(tenant).await.unwrap();

    let committed = tx.create(human_user("commit@example.test")).await.unwrap();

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
        oauth_transaction_id: None,
        expires_at: now - Duration::minutes(5),
    };

    repo.create(tenant, expired.clone()).await.unwrap();

    let oauth_txn = Uuid::new_v4();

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
        oauth_transaction_id: Some(oauth_txn),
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
    assert_eq!(consumed.oauth_transaction_id, Some(oauth_txn));
    assert!(repo.consume(tenant, &active.state).await.unwrap().is_none());

    let stale = PendingLogin {
        state: format!("stale-{}", Uuid::new_v4()),
        expires_at: now - Duration::seconds(1),
        ..expired
    };

    repo.create(tenant, stale.clone()).await.unwrap();

    assert_eq!(repo.delete_expired(Utc::now()).await.unwrap(), 1);
    assert!(repo.consume(tenant, &stale.state).await.unwrap().is_none());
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
                    plugin: "@example/plugin".parse().unwrap(),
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
            plugin: "@example/tx".parse().unwrap(),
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
            plugin: "@example/tx".parse().unwrap(),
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
                    plugin: "@example/plugin".parse().unwrap(),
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
        plugin: "@example/child".parse().unwrap(),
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
            .set_root_plugin_instance(other_tenant, child.id)
            .await
            .is_err()
    );

    tenants
        .set_root_plugin_instance(tenant, child.id)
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

    assert!(tenants.get(tenant).await.is_err());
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
        .create(tenant, human_user("alice@example.com"))
        .await
        .unwrap()
        .id;

    let bob = users
        .create(tenant, human_user("bob@example.com"))
        .await
        .unwrap()
        .id;

    let eve = users
        .create(other, human_user("eve@example.com"))
        .await
        .unwrap()
        .id;

    let instance = |parent, name: &str| NewPluginInstance {
        plugin: name.parse().unwrap(),
        parent,
        config: JsonObject::new(),
        metadata: object(json!({"title": "Roadmap"})),
    };

    let root = repo
        .create_instance(tenant, alice, instance(None, "@canopy/plugin-workspace"))
        .await
        .unwrap();

    let child = repo
        .create_instance(
            tenant,
            alice,
            instance(Some(root.id), "@canopy/plugin-todo"),
        )
        .await
        .unwrap();

    let sibling = repo
        .create_instance(
            tenant,
            alice,
            instance(Some(root.id), "@canopy/plugin-chat"),
        )
        .await
        .unwrap();

    let grandchild = repo
        .create_instance(
            tenant,
            alice,
            instance(Some(child.id), "@canopy/plugin-todo"),
        )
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
                plugin: Some(child.plugin.clone()),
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
        .create(tenant, human_user("alice@example.com"))
        .await
        .unwrap()
        .id;

    let bob = users
        .create(tenant, human_user("bob@example.com"))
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
                plugin: "@example/item".parse().unwrap(),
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
        .update(
            tenant,
            bob,
            UserPatch {
                status: Some(UserStatus::Inactive),
                ..Default::default()
            },
        )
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
        .create(tenant, human_user("alice@example.com"))
        .await
        .unwrap()
        .id;

    let bob = users
        .create(tenant, human_user("bob@example.com"))
        .await
        .unwrap()
        .id;

    let root = PluginInstanceId::from(Uuid::new_v4());

    super::seed_instance(db, tenant, root).await;
    tenants
        .set_root_plugin_instance(tenant, root)
        .await
        .unwrap();

    let first = repo
        .create_instance(
            tenant,
            alice,
            NewPluginInstance {
                plugin: "@canopy/plugin-todo".parse().unwrap(),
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
                plugin: "@canopy/plugin-todo".parse().unwrap(),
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
    let oauth = SeaOrmPendingOAuthAuthorizationRepository::new(db.clone());

    let tenant = super::create_tenant(
        &tenants,
        NewTenant {
            slug: format!("oauth-{}", Uuid::new_v4().simple())
                .parse()
                .unwrap(),
            auth: AuthConfig::Disabled,
        },
    )
    .await
    .unwrap();

    let user = users
        .create(tenant.id, human_user("oauth-user@example.test"))
        .await
        .unwrap();

    let now = Utc::now();
    let pending_id = Uuid::new_v4();

    let pending = PendingOAuthAuthorization {
        id: pending_id,
        client_id: "https://client.example/oauth/client.json".into(),
        client_name: "Test Client".into(),
        redirect_uri: "http://127.0.0.1:45678/callback".into(),
        redirect_uri_was_explicit: true,
        state: Some("state-1".into()),
        code_challenge: "a".repeat(43),
        resource: "https://canopy.example/mcp".into(),
        scopes: vec!["mcp:access".into()],
        browser_binding_hash: "binding-hash".into(),
        requested_tenant_slug: None,
        reviewed_tenant_id: None,
        reviewed_user_id: None,
        created_at: now,
        expires_at: now + Duration::minutes(10),
    };

    oauth.create_pending_authorization(pending).await.unwrap();

    assert!(
        oauth
            .bind_pending_authorization_account(pending_id, tenant.id, user.id)
            .await
            .unwrap()
    );

    // Binding is write-once: a second bind attempt cannot overwrite the account.
    assert!(
        !oauth
            .bind_pending_authorization_account(
                pending_id,
                TenantId::from(Uuid::new_v4()),
                UserId::from(Uuid::new_v4()),
            )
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
}

pub async fn sessions(db: &Db) {
    use canopy_server_repositories::session::{Session, SessionRepository};
    use canopy_server_repositories_seaorm::SeaOrmSessionRepository;

    let tenants = SeaOrmTenantRepository::new(db.clone());
    let users = SeaOrmUserRepository::new(db.clone());
    let sessions = SeaOrmSessionRepository::new(db.clone());
    let now = Utc::now();

    let tenant = super::create_tenant(
        &tenants,
        NewTenant {
            slug: format!("sess-a-{}", Uuid::new_v4().simple())
                .parse()
                .unwrap(),
            auth: AuthConfig::Disabled,
        },
    )
    .await
    .unwrap();

    let other_tenant = super::create_tenant(
        &tenants,
        NewTenant {
            slug: format!("sess-b-{}", Uuid::new_v4().simple())
                .parse()
                .unwrap(),
            auth: AuthConfig::Disabled,
        },
    )
    .await
    .unwrap();

    let user = users
        .create(tenant.id, human_user("alice@example.test"))
        .await
        .unwrap();

    let other_user = users
        .create(other_tenant.id, human_user("bob@example.test"))
        .await
        .unwrap();

    let session = Session {
        id: Uuid::new_v4(),
        user_id: user.id,
        tenant_id: tenant.id,
        identity_provider_issuer: "https://example.test".into(),
        token_hash: vec![1; 32],
        authenticated_at: now,
        created_at: now,
        expires_at: now + Duration::hours(1),
        revoked_at: None,
    };

    let other = Session {
        id: Uuid::new_v4(),
        tenant_id: other_tenant.id,
        user_id: other_user.id,
        token_hash: vec![2; 32],
        ..session.clone()
    };

    sessions.create(session.clone()).await.unwrap();
    sessions.create(other.clone()).await.unwrap();

    sessions.revoke_user(tenant.id, user.id, now).await.unwrap();

    let found = sessions.find(&session.token_hash).await.unwrap().unwrap();

    assert_eq!(found.id, session.id);
    assert!(found.revoked_at.is_some());

    let retained = sessions.find(&other.token_hash).await.unwrap().unwrap();

    assert!(retained.revoked_at.is_none());

    sessions.revoke(other.id, now).await.unwrap();

    assert!(
        sessions
            .find(&other.token_hash)
            .await
            .unwrap()
            .unwrap()
            .revoked_at
            .is_some()
    );

    sessions
        .delete_expired(now + Duration::hours(2))
        .await
        .unwrap();

    assert!(sessions.find(&session.token_hash).await.unwrap().is_none());

    let cascade_session = Session {
        id: Uuid::new_v4(),
        token_hash: vec![3; 32],
        ..other.clone()
    };

    sessions.create(cascade_session.clone()).await.unwrap();
    tenants.delete(other_tenant.id).await.unwrap();

    assert!(
        sessions
            .find(&cascade_session.token_hash)
            .await
            .unwrap()
            .is_none()
    );
}

pub async fn agent_users_crud_and_cascade(db: &Db) {
    use canopy_server_repositories::users::{AgentTransportConfig, UserKind};

    let tenants = SeaOrmTenantRepository::new(db.clone());
    let users = SeaOrmUserRepository::new(db.clone());

    let tenant = super::create_tenant(
        &tenants,
        NewTenant {
            slug: format!("agents-{}", Uuid::new_v4().simple())
                .parse()
                .unwrap(),
            auth: AuthConfig::Disabled,
        },
    )
    .await
    .unwrap();

    let admin = users
        .create(tenant.id, human_user("admin@agents.test"))
        .await
        .unwrap();

    let http_transport = AgentTransportConfig::AcpHttp {
        endpoint_url: "https://agent.example.test/acp".into(),
        bearer_token: Some("secret-token".into()),
        headers: vec![("x-custom".into(), "value".into())],
        mcp_token_ttl_seconds: Some(1800),
    };

    let agent = users
        .create(
            tenant.id,
            NewUser {
                display_name: "Helper Agent".into(),
                role: UserRole::Member,
                details: UserDetails::Agent(AgentDetails {
                    description: Some("Assists in chat".into()),
                    system_prompt: Some("You are helpful.".into()),
                    transport: http_transport.clone(),
                    created_by: Some(admin.id),
                }),
            },
        )
        .await
        .unwrap();

    assert_eq!(agent.kind(), UserKind::Agent);
    assert_eq!(agent.display_name, "Helper Agent");
    assert_eq!(agent.email(), None);

    assert_eq!(
        agent.details,
        UserDetails::Agent(AgentDetails {
            description: Some("Assists in chat".into()),
            system_prompt: Some("You are helpful.".into()),
            transport: http_transport,
            created_by: Some(admin.id),
        })
    );

    let listed = users.list(tenant.id, Some(UserKind::Agent)).await.unwrap();

    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, agent.id);

    let stdio_transport = AgentTransportConfig::AcpStdio {
        command: "npx".into(),
        args: vec!["@example/acp-agent".into()],
        env: vec![("LOG_LEVEL".into(), "info".into())],
        mcp_token_ttl_seconds: Some(900),
    };

    let updated = users
        .update(
            tenant.id,
            agent.id,
            UserPatch {
                display_name: Some("Helper v2".into()),
                status: Some(UserStatus::Inactive),
                details: Some(UserDetailsPatch::Agent {
                    description: None,
                    system_prompt: Some(None),
                    transport: Some(stdio_transport.clone()),
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(updated.revision, agent.revision + 1);
    assert_eq!(updated.display_name, "Helper v2");
    assert_eq!(updated.status, UserStatus::Inactive);

    assert_eq!(
        updated.details,
        UserDetails::Agent(AgentDetails {
            description: Some("Assists in chat".into()),
            system_prompt: None,
            transport: stdio_transport,
            created_by: Some(admin.id),
        })
    );

    let profile_err = users
        .update(
            tenant.id,
            agent.id,
            UserPatch {
                details: Some(UserDetailsPatch::Human(human_details("nope@agents.test"))),
                ..Default::default()
            },
        )
        .await;

    assert!(matches!(profile_err, Err(UserRepositoryError::NotFound)));

    assert!(users.delete(tenant.id, admin.id).await.unwrap().is_some());

    let reloaded = users.get(tenant.id, agent.id).await.unwrap().unwrap();

    assert!(matches!(
        reloaded.details,
        UserDetails::Agent(AgentDetails {
            created_by: None,
            ..
        })
    ));
}

pub async fn acp_sessions_atomic_claim_and_isolation(db: &Db) {
    use canopy_server_repositories::{
        acp_session::{
            AcpSessionId, AcpSessionRepository, AcpSessionRepositoryError, AcpSessionState,
            AcpSessionSubscriptionFilter, NewAcpSession, NewAcpSessionSubscription,
        },
        plugin::{NewPluginInstance, PluginRepository},
        users::AgentTransportConfig,
    };
    use canopy_server_repositories_seaorm::SeaOrmAcpSessionRepository;

    let tenants = SeaOrmTenantRepository::new(db.clone());
    let users = SeaOrmUserRepository::new(db.clone());
    let plugins = SeaOrmPluginRepository::new(db.clone());
    let sessions = SeaOrmAcpSessionRepository::new(db.clone());

    let tenant = super::create_tenant(
        &tenants,
        NewTenant {
            slug: format!("acp-{}", Uuid::new_v4().simple()).parse().unwrap(),
            auth: AuthConfig::Disabled,
        },
    )
    .await
    .unwrap();

    let other_tenant = super::create_tenant(
        &tenants,
        NewTenant {
            slug: format!("acp-other-{}", Uuid::new_v4().simple())
                .parse()
                .unwrap(),
            auth: AuthConfig::Disabled,
        },
    )
    .await
    .unwrap();

    let agent = users
        .create(
            tenant.id,
            NewUser {
                display_name: "Helper".into(),
                role: UserRole::Member,
                details: UserDetails::Agent(AgentDetails {
                    description: None,
                    system_prompt: Some("Help out.".into()),
                    transport: AgentTransportConfig::AcpHttp {
                        endpoint_url: "https://agent.example.test/acp".into(),
                        bearer_token: None,
                        headers: vec![],
                        mcp_token_ttl_seconds: Some(3600),
                    },
                    created_by: None,
                }),
            },
        )
        .await
        .unwrap();

    let instance = plugins
        .create_instance(
            tenant.id,
            agent.id,
            NewPluginInstance {
                plugin: "@canopy/plugin-chat".parse().unwrap(),
                parent: None,
                config: Default::default(),
                metadata: Default::default(),
            },
        )
        .await
        .unwrap();

    let session_id = AcpSessionId::from(Uuid::new_v4());

    // Atomic create inside PluginRepositoryTransaction: rollback leaves no session or subscriptions.
    let mut tx = plugins
        .begin_transaction(tenant.id, agent.id)
        .await
        .unwrap();

    tx.create_acp_session(
        NewAcpSession {
            id: session_id,
            agent_user_id: agent.id,
        },
        vec![NewAcpSessionSubscription {
            session_id,
            plugin_instance_id: instance.id,
            event_name: Some("message_posted".into()),
            filter: Some(object(json!({ "thread_id": "t1" }))),
        }],
    )
    .await
    .unwrap();

    tx.rollback().await.unwrap();
    assert!(sessions.get(tenant.id, session_id).await.unwrap().is_none());

    // Commit persists session and initial subscription atomically.
    let mut tx = plugins
        .begin_transaction(tenant.id, agent.id)
        .await
        .unwrap();

    let created = tx
        .create_acp_session(
            NewAcpSession {
                id: session_id,
                agent_user_id: agent.id,
            },
            vec![NewAcpSessionSubscription {
                session_id,
                plugin_instance_id: instance.id,
                event_name: Some("message_posted".into()),
                filter: Some(object(json!({ "thread_id": "t1" }))),
            }],
        )
        .await
        .unwrap();

    tx.commit().await.unwrap();

    assert_eq!(created.state, AcpSessionState::Creating);

    let ready = sessions
        .update_state(
            tenant.id,
            session_id,
            AcpSessionState::Ready {
                remote_session_id: "remote_sess_123".into(),
            },
        )
        .await
        .unwrap();

    assert_eq!(
        ready.state,
        AcpSessionState::Ready {
            remote_session_id: "remote_sess_123".into()
        }
    );

    let failed_session_id = AcpSessionId::from(Uuid::new_v4());

    sessions
        .create(
            tenant.id,
            NewAcpSession {
                id: failed_session_id,
                agent_user_id: agent.id,
            },
            vec![],
        )
        .await
        .unwrap();

    let failed = sessions
        .update_state(tenant.id, failed_session_id, AcpSessionState::Failed)
        .await
        .unwrap();

    assert_eq!(failed.state, AcpSessionState::Failed);

    assert!(matches!(
        sessions
            .update_state(other_tenant.id, session_id, AcpSessionState::Failed)
            .await,
        Err(AcpSessionRepositoryError::NotFound)
    ));

    // Tenant isolation: another tenant cannot read this session.
    assert!(
        sessions
            .get(other_tenant.id, session_id)
            .await
            .unwrap()
            .is_none()
    );

    let listed = sessions.list(tenant.id, Some(agent.id)).await.unwrap();

    assert_eq!(listed.len(), 2);
    assert!(listed.iter().any(|s| s.id == session_id));
    assert!(listed.iter().any(|s| s.id == failed_session_id));

    let all_tenant_sessions = sessions.list(tenant.id, None).await.unwrap();

    assert_eq!(all_tenant_sessions.len(), 2);

    // Subscription matching and management.
    let matched = sessions
        .find_matching_subscriptions(tenant.id, instance.id, "message_posted")
        .await
        .unwrap();

    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].session.id, session_id);

    assert_eq!(
        matched[0].subscription.filter,
        Some(object(json!({ "thread_id": "t1" })))
    );

    let wildcard = sessions
        .create_subscription(
            tenant.id,
            NewAcpSessionSubscription {
                session_id,
                plugin_instance_id: instance.id,
                event_name: None,
                filter: None,
            },
        )
        .await
        .unwrap();

    let all_subs = sessions
        .list_subscriptions(
            tenant.id,
            AcpSessionSubscriptionFilter {
                session_id: Some(session_id),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(all_subs.len(), 2);

    let instance_subs = sessions
        .list_subscriptions(
            tenant.id,
            AcpSessionSubscriptionFilter {
                session_id: Some(session_id),
                plugin_instance_id: Some(instance.id),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(instance_subs.len(), 2);

    let other_instance_subs = sessions
        .list_subscriptions(
            tenant.id,
            AcpSessionSubscriptionFilter {
                session_id: Some(session_id),
                plugin_instance_id: Some(
                    canopy_server_repositories::plugin::PluginInstanceId::from(Uuid::new_v4()),
                ),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    assert!(other_instance_subs.is_empty());

    assert_eq!(
        sessions
            .delete_subscriptions(tenant.id, session_id, Some(wildcard.id))
            .await
            .unwrap(),
        1
    );

    // Deleting the plugin instance cascades only its subscriptions, preserving the session.
    let mut tx = plugins
        .begin_transaction(tenant.id, agent.id)
        .await
        .unwrap();
    tx.delete_instance(instance.id).await.unwrap();
    tx.commit().await.unwrap();

    assert!(
        sessions
            .list_subscriptions(
                tenant.id,
                AcpSessionSubscriptionFilter {
                    session_id: Some(session_id),
                    ..Default::default()
                },
            )
            .await
            .unwrap()
            .is_empty()
    );
    assert!(sessions.get(tenant.id, session_id).await.unwrap().is_some());

    // ON DELETE CASCADE removes acp_sessions when the agent user is deleted.
    assert!(users.delete(tenant.id, agent.id).await.unwrap().is_some());
    assert!(sessions.get(tenant.id, session_id).await.unwrap().is_none());
}

pub async fn rpc_idempotency_keys_lifecycle_and_isolation(db: &Db) {
    use canopy_server_repositories::idempotency::{
        ClaimIdempotencyKey, ClaimOutcome, IdempotencyKey, IdempotencyRepository,
        IdempotencyResponse, IdempotencyScope, IdempotencyStatus,
    };
    use canopy_server_repositories_seaorm::SeaOrmIdempotencyRepository;

    let tenants = SeaOrmTenantRepository::new(db.clone());
    let users = SeaOrmUserRepository::new(db.clone());
    let plugins = SeaOrmPluginRepository::new(db.clone());
    let idempotency = SeaOrmIdempotencyRepository::new(db.clone());

    let tenant = super::create_tenant(
        &tenants,
        NewTenant {
            slug: format!("idem-a-{}", Uuid::new_v4().simple())
                .parse()
                .unwrap(),
            auth: AuthConfig::Disabled,
        },
    )
    .await
    .unwrap();

    let other_tenant = super::create_tenant(
        &tenants,
        NewTenant {
            slug: format!("idem-b-{}", Uuid::new_v4().simple())
                .parse()
                .unwrap(),
            auth: AuthConfig::Disabled,
        },
    )
    .await
    .unwrap();

    let user = users
        .create(tenant.id, human_user("alice@idem.test"))
        .await
        .unwrap();

    let other_user = users
        .create(tenant.id, human_user("bob@idem.test"))
        .await
        .unwrap();

    let other_tenant_user = users
        .create(other_tenant.id, human_user("carol@idem.test"))
        .await
        .unwrap();

    let plugin: PluginName = "@acme/demo".parse().unwrap();

    let instance = plugins
        .create_instance(
            tenant.id,
            user.id,
            NewPluginInstance {
                plugin: plugin.clone(),
                parent: None,
                config: Default::default(),
                metadata: Default::default(),
            },
        )
        .await
        .unwrap();

    let other_instance = plugins
        .create_instance(
            other_tenant.id,
            other_tenant_user.id,
            NewPluginInstance {
                plugin,
                parent: None,
                config: Default::default(),
                metadata: Default::default(),
            },
        )
        .await
        .unwrap();

    let key = IdempotencyKey::try_from("0196f8c0-0000-7000-8000-000000000001").unwrap();
    let now = Utc::now();
    let lease_one = Uuid::new_v4();
    let lease_two = Uuid::new_v4();
    let request_hash = vec![0xaa; 32];

    let scope = IdempotencyScope {
        tenant_id: tenant.id,
        user_id: user.id,
        plugin_instance_id: instance.id,
        key: key.clone(),
    };

    let outcome = idempotency
        .claim(ClaimIdempotencyKey {
            scope: scope.clone(),
            request_hash: request_hash.clone(),
            lease_token: lease_one,
            locked_until: now + Duration::seconds(30),
            created_at: now,
            expires_at: now + Duration::hours(24),
        })
        .await
        .unwrap();

    assert_eq!(outcome, ClaimOutcome::Acquired);

    // Same key in a different user or tenant scope is isolated and acquires independently.
    let other_user_scope = IdempotencyScope {
        tenant_id: tenant.id,
        user_id: other_user.id,
        plugin_instance_id: instance.id,
        key: key.clone(),
    };

    assert_eq!(
        idempotency
            .claim(ClaimIdempotencyKey {
                scope: other_user_scope.clone(),
                request_hash: request_hash.clone(),
                lease_token: Uuid::new_v4(),
                locked_until: now + Duration::seconds(30),
                created_at: now,
                expires_at: now + Duration::hours(24),
            })
            .await
            .unwrap(),
        ClaimOutcome::Acquired
    );

    let other_tenant_scope = IdempotencyScope {
        tenant_id: other_tenant.id,
        user_id: other_tenant_user.id,
        plugin_instance_id: other_instance.id,
        key: key.clone(),
    };

    assert_eq!(
        idempotency
            .claim(ClaimIdempotencyKey {
                scope: other_tenant_scope,
                request_hash: request_hash.clone(),
                lease_token: Uuid::new_v4(),
                locked_until: now + Duration::seconds(30),
                created_at: now,
                expires_at: now + Duration::hours(24),
            })
            .await
            .unwrap(),
        ClaimOutcome::Acquired
    );

    // Duplicate claim in the same scope returns the existing processing record.
    let duplicate = idempotency
        .claim(ClaimIdempotencyKey {
            scope: scope.clone(),
            request_hash: vec![0xbb; 32],
            lease_token: lease_two,
            locked_until: now + Duration::seconds(60),
            created_at: now,
            expires_at: now + Duration::hours(24),
        })
        .await
        .unwrap();

    match duplicate {
        ClaimOutcome::Existing(record) => {
            assert_eq!(record.scope, scope);
            assert_eq!(record.request_hash, request_hash);
            assert!(matches!(
                record.status,
                IdempotencyStatus::Processing { lease_token, .. } if lease_token == lease_one
            ));
        }
        ClaimOutcome::Acquired => panic!("expected existing processing record"),
    }

    // Reclaim before lease expiry must fail.
    assert!(
        !idempotency
            .reclaim(
                &scope,
                now + Duration::seconds(10),
                lease_two,
                now + Duration::seconds(90),
                now + Duration::hours(24),
            )
            .await
            .unwrap()
    );

    // Reclaim at/after lease expiry succeeds and replaces lease_token.
    assert!(
        idempotency
            .reclaim(
                &scope,
                now + Duration::seconds(31),
                lease_two,
                now + Duration::seconds(90),
                now + Duration::hours(24),
            )
            .await
            .unwrap()
    );

    // Stale lease_one cannot complete or release the record.
    assert!(
        !idempotency
            .complete(
                &scope,
                lease_one,
                IdempotencyResponse::Ok(serde_json::json!({ "stale": true })),
            )
            .await
            .unwrap()
    );

    assert!(!idempotency.release(&scope, lease_one).await.unwrap());

    // Completing inside PluginRepositoryTransaction commits atomically when fenced by lease_two.
    let mut tx = plugins.begin_transaction(tenant.id, user.id).await.unwrap();

    assert!(
        tx.complete_idempotency_key(
            &scope,
            lease_two,
            IdempotencyResponse::Ok(serde_json::json!({ "created": 42 })),
        )
        .await
        .unwrap()
    );

    tx.commit().await.unwrap();

    let replayed = idempotency
        .claim(ClaimIdempotencyKey {
            scope: scope.clone(),
            request_hash: request_hash.clone(),
            lease_token: Uuid::new_v4(),
            locked_until: now + Duration::seconds(30),
            created_at: now,
            expires_at: now + Duration::hours(24),
        })
        .await
        .unwrap();

    match replayed {
        ClaimOutcome::Existing(record) => {
            assert_eq!(
                record.status,
                IdempotencyStatus::Completed(IdempotencyResponse::Ok(
                    serde_json::json!({ "created": 42 })
                ))
            );
        }
        ClaimOutcome::Acquired => panic!("expected completed record"),
    }

    // Completing with an Error response round-trips its structured JSON payload.
    let err_scope = IdempotencyScope {
        tenant_id: tenant.id,
        user_id: user.id,
        plugin_instance_id: instance.id,
        key: IdempotencyKey::try_from("0196f8c0-0000-7000-8000-000000000002").unwrap(),
    };

    let err_lease = Uuid::new_v4();

    assert_eq!(
        idempotency
            .claim(ClaimIdempotencyKey {
                scope: err_scope.clone(),
                request_hash: request_hash.clone(),
                lease_token: err_lease,
                locked_until: now + Duration::seconds(30),
                created_at: now,
                expires_at: now + Duration::hours(1),
            })
            .await
            .unwrap(),
        ClaimOutcome::Acquired
    );

    let error_payload = serde_json::json!({
        "code": "invalid_argument",
        "message": "title required",
        "details": { "field": "title" },
    });

    assert!(
        idempotency
            .complete(
                &err_scope,
                err_lease,
                IdempotencyResponse::Error(error_payload.clone()),
            )
            .await
            .unwrap()
    );

    match idempotency
        .claim(ClaimIdempotencyKey {
            scope: err_scope.clone(),
            request_hash: request_hash.clone(),
            lease_token: Uuid::new_v4(),
            locked_until: now + Duration::seconds(30),
            created_at: now,
            expires_at: now + Duration::hours(1),
        })
        .await
        .unwrap()
    {
        ClaimOutcome::Existing(record) => {
            assert_eq!(
                record.status,
                IdempotencyStatus::Completed(IdempotencyResponse::Error(error_payload))
            );
        }
        ClaimOutcome::Acquired => panic!("expected cached error response"),
    }

    // Release deletes an in-flight record when fenced by its active lease_token.
    let release_scope = IdempotencyScope {
        tenant_id: tenant.id,
        user_id: user.id,
        plugin_instance_id: instance.id,
        key: IdempotencyKey::try_from("0196f8c0-0000-7000-8000-000000000003").unwrap(),
    };

    let release_lease = Uuid::new_v4();

    assert_eq!(
        idempotency
            .claim(ClaimIdempotencyKey {
                scope: release_scope.clone(),
                request_hash: request_hash.clone(),
                lease_token: release_lease,
                locked_until: now + Duration::seconds(30),
                created_at: now,
                expires_at: now + Duration::hours(24),
            })
            .await
            .unwrap(),
        ClaimOutcome::Acquired
    );

    assert!(
        idempotency
            .release(&release_scope, release_lease)
            .await
            .unwrap()
    );

    // Released key can be claimed again.
    assert_eq!(
        idempotency
            .claim(ClaimIdempotencyKey {
                scope: release_scope,
                request_hash,
                lease_token: Uuid::new_v4(),
                locked_until: now + Duration::seconds(30),
                created_at: now,
                expires_at: now + Duration::hours(24),
            })
            .await
            .unwrap(),
        ClaimOutcome::Acquired
    );

    // delete_expired removes only records whose expires_at <= before.
    let deleted = idempotency
        .delete_expired(now + Duration::hours(2), 100)
        .await
        .unwrap();

    assert_eq!(deleted, 1);

    let deleted_rest = idempotency
        .delete_expired(now + Duration::hours(25), 100)
        .await
        .unwrap();

    assert!(deleted_rest >= 3);
}

pub async fn tasks_queue_fifo_leasing_and_cleanup(db: &Db) {
    use canopy_server_repositories::task::{NewTask, TaskOutcome, TaskRepository};
    use canopy_server_repositories_seaorm::SeaOrmTaskRepository;

    let tenants = SeaOrmTenantRepository::new(db.clone());
    let users = SeaOrmUserRepository::new(db.clone());
    let plugins = SeaOrmPluginRepository::new(db.clone());
    let tasks = SeaOrmTaskRepository::new(db.clone());

    let tenant = super::create_tenant(
        &tenants,
        NewTenant {
            slug: format!("tasks-{}", Uuid::new_v4().simple())
                .parse()
                .unwrap(),
            auth: AuthConfig::Disabled,
        },
    )
    .await
    .unwrap();

    let user = users
        .create(tenant.id, human_user("worker@tasks.test"))
        .await
        .unwrap();

    let now = Utc::now();

    // Enqueueing inside a rolled-back PluginRepositoryTransaction leaves zero tasks.
    let mut rolled_back_tx = plugins.begin_transaction(tenant.id, user.id).await.unwrap();

    rolled_back_tx
        .enqueue_tasks(vec![NewTask {
            tenant_id: tenant.id,
            kind: "plugin_event".into(),
            ordering_key: None,
            dedupe_key: None,
            payload: serde_json::json!({ "rolled_back": true }),
            max_attempts: 3,
            available_at: now,
        }])
        .await
        .unwrap();

    rolled_back_tx.rollback().await.unwrap();

    assert!(
        tasks
            .claim_next(now, Uuid::new_v4(), now + Duration::seconds(30))
            .await
            .unwrap()
            .is_none()
    );

    // Enqueueing two ordered tasks for the same key and one unordered task atomically.
    let mut tx = plugins.begin_transaction(tenant.id, user.id).await.unwrap();

    let ids = tx
        .enqueue_tasks(vec![
            NewTask {
                tenant_id: tenant.id,
                kind: "ordered".into(),
                ordering_key: Some("session:1".into()),
                dedupe_key: None,
                payload: serde_json::json!({ "step": 1 }),
                max_attempts: 3,
                available_at: now,
            },
            NewTask {
                tenant_id: tenant.id,
                kind: "ordered".into(),
                ordering_key: Some("session:1".into()),
                dedupe_key: None,
                payload: serde_json::json!({ "step": 2 }),
                max_attempts: 3,
                available_at: now,
            },
            NewTask {
                tenant_id: tenant.id,
                kind: "unordered".into(),
                ordering_key: None,
                dedupe_key: None,
                payload: serde_json::json!({ "free": true }),
                max_attempts: 3,
                available_at: now,
            },
        ])
        .await
        .unwrap();

    tx.commit().await.unwrap();

    assert_eq!(ids.len(), 3);

    // First claim gets ordered step 1.
    let lease_one = Uuid::new_v4();

    let first = tasks
        .claim_next(now, lease_one, now + Duration::seconds(30))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(first.id, ids[0]);
    assert_eq!(first.attempts, 1);

    // Second concurrent claim skips ordered step 2 (blocked by step 1) and gets the unordered task.
    let lease_unordered = Uuid::new_v4();

    let second = tasks
        .claim_next(now, lease_unordered, now + Duration::seconds(30))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(second.id, ids[2]);

    assert!(
        tasks
            .finish(
                second.id,
                lease_unordered,
                TaskOutcome::Completed {
                    completed_at: now + Duration::seconds(5),
                },
            )
            .await
            .unwrap()
    );

    // Third claim finds nothing because ordered step 2 is still blocked by step 1.
    assert!(
        tasks
            .claim_next(now, Uuid::new_v4(), now + Duration::seconds(30))
            .await
            .unwrap()
            .is_none()
    );

    // Heartbeat extends the lease when fenced by the active lease_token.
    assert!(
        tasks
            .heartbeat(first.id, lease_one, now + Duration::seconds(60))
            .await
            .unwrap()
    );

    assert!(
        !tasks
            .heartbeat(first.id, Uuid::new_v4(), now + Duration::seconds(60))
            .await
            .unwrap()
    );

    // Expired processing lease is reclaimed in place.
    let lease_reclaimed = Uuid::new_v4();

    let reclaimed = tasks
        .claim_next(
            now + Duration::seconds(61),
            lease_reclaimed,
            now + Duration::seconds(90),
        )
        .await
        .unwrap()
        .unwrap();

    assert_eq!(reclaimed.id, ids[0]);
    assert_eq!(reclaimed.attempts, 2);

    // Retrying step 1 with future available_at keeps step 2 blocked until step 1 finishes.
    assert!(
        tasks
            .finish(
                reclaimed.id,
                lease_reclaimed,
                TaskOutcome::Retry {
                    available_at: now + Duration::seconds(120),
                    error: "transient".into(),
                },
            )
            .await
            .unwrap()
    );

    assert!(
        tasks
            .claim_next(
                now + Duration::seconds(100),
                Uuid::new_v4(),
                now + Duration::seconds(130),
            )
            .await
            .unwrap()
            .is_none()
    );

    // After backoff expires, step 1 is claimed again and completed, unblocking step 2.
    let lease_final = Uuid::new_v4();

    let retried = tasks
        .claim_next(
            now + Duration::seconds(121),
            lease_final,
            now + Duration::seconds(150),
        )
        .await
        .unwrap()
        .unwrap();

    assert_eq!(retried.id, ids[0]);
    assert_eq!(retried.attempts, 3);

    assert!(
        tasks
            .finish(
                retried.id,
                lease_final,
                TaskOutcome::Completed {
                    completed_at: now + Duration::seconds(122),
                },
            )
            .await
            .unwrap()
    );

    let step_two_lease = Uuid::new_v4();

    let step_two = tasks
        .claim_next(
            now + Duration::seconds(122),
            step_two_lease,
            now + Duration::seconds(150),
        )
        .await
        .unwrap()
        .unwrap();

    assert_eq!(step_two.id, ids[1]);

    assert!(
        tasks
            .finish(
                step_two.id,
                step_two_lease,
                TaskOutcome::Failed {
                    completed_at: now + Duration::seconds(123),
                    error: "permanent".into(),
                },
            )
            .await
            .unwrap()
    );

    // Batched cleanup removes terminal tasks up to `limit`.
    let removed_one = tasks
        .delete_terminal_before(now + Duration::seconds(200), 1)
        .await
        .unwrap();

    assert_eq!(removed_one, 1);

    let removed_rest = tasks
        .delete_terminal_before(now + Duration::seconds(200), 10)
        .await
        .unwrap();

    assert_eq!(removed_rest, 2);

    // Duplicate (tenant_id, dedupe_key) is ignored via ON CONFLICT DO NOTHING.
    let dedupe = NewTask {
        tenant_id: tenant.id,
        kind: "acp_prompt".into(),
        ordering_key: Some("session:dedupe".into()),
        dedupe_key: Some("plugin_event:evt-1:session:dedupe".into()),
        payload: serde_json::json!({ "prompt": "once" }),
        max_attempts: 3,
        available_at: now,
    };

    tasks.enqueue(vec![dedupe.clone()]).await.unwrap();
    tasks.enqueue(vec![dedupe]).await.unwrap();

    let first_dedupe = tasks
        .claim_next(now, Uuid::new_v4(), now + Duration::seconds(30))
        .await
        .unwrap()
        .unwrap();

    assert!(
        tasks
            .finish(
                first_dedupe.id,
                first_dedupe.lease_token,
                TaskOutcome::Completed { completed_at: now },
            )
            .await
            .unwrap()
    );

    assert!(
        tasks
            .claim_next(now, Uuid::new_v4(), now + Duration::seconds(30))
            .await
            .unwrap()
            .is_none()
    );
}

pub async fn live_objects_contract(db: &Db) {
    use std::num::NonZeroU16;

    use canopy_server_repositories::live_object::{
        LiveObjectKind, LiveObjectName, LiveObjectQuery, LiveObjectRepository,
        LiveObjectRepositoryError, NewLiveObject, NewNamedLiveObject,
    };
    use canopy_server_repositories_seaorm::SeaOrmLiveObjectRepository;

    let tenants = SeaOrmTenantRepository::new(db.clone());
    let users = SeaOrmUserRepository::new(db.clone());
    let plugins = SeaOrmPluginRepository::new(db.clone());
    let repo =
        SeaOrmLiveObjectRepository::new(db.clone()).with_max_page_size(NonZeroU16::new(2).unwrap());

    let slug = format!("live-{}", Uuid::new_v4().simple());

    let tenant = super::create_tenant(
        &tenants,
        NewTenant {
            slug: slug.parse().unwrap(),
            auth: AuthConfig::Disabled,
        },
    )
    .await
    .unwrap();

    let alice = users
        .create(tenant.id, human_user("alice-live@example.com"))
        .await
        .unwrap();

    let bob = users
        .create(tenant.id, human_user("bob-live@example.com"))
        .await
        .unwrap();

    let instance = plugins
        .create_instance(
            tenant.id,
            alice.id,
            NewPluginInstance {
                plugin: "@canopy/plugin-document".parse().unwrap(),
                parent: None,
                config: Default::default(),
                metadata: Default::default(),
            },
        )
        .await
        .unwrap();

    let name = LiveObjectName::new("main").unwrap();

    let (first, created_first) = repo
        .get_or_create(
            tenant.id,
            alice.id,
            NewNamedLiveObject {
                plugin_instance_id: instance.id,
                name: name.clone(),
                kind: LiveObjectKind::new("doc.v1").unwrap(),
                initial_bytes: Some(vec![1, 2, 3]),
            },
        )
        .await
        .unwrap();

    assert!(created_first);
    assert_eq!(first.name.as_ref(), Some(&name));
    assert_eq!(first.latest_seq, 1);
    assert_eq!(first.byte_size, 3);

    let (second, created_second) = repo
        .get_or_create(
            tenant.id,
            alice.id,
            NewNamedLiveObject {
                plugin_instance_id: instance.id,
                name: name.clone(),
                kind: LiveObjectKind::new("doc.v1").unwrap(),
                initial_bytes: Some(vec![9, 9, 9]),
            },
        )
        .await
        .unwrap();

    assert!(!created_second);
    assert_eq!(second.id, first.id);

    let fetched = repo
        .get_by_name(tenant.id, instance.id, &name)
        .await
        .unwrap();

    assert_eq!(fetched.as_ref().map(|r| r.id), Some(first.id));

    let conflict = repo
        .create(
            tenant.id,
            alice.id,
            NewLiveObject {
                plugin_instance_id: instance.id,
                name: Some(name.clone()),
                kind: LiveObjectKind::new("doc.v1").unwrap(),
                initial_bytes: None,
            },
        )
        .await;

    assert!(matches!(
        conflict,
        Err(LiveObjectRepositoryError::NameConflict)
    ));

    let unnamed_a = repo
        .create(
            tenant.id,
            alice.id,
            NewLiveObject {
                plugin_instance_id: instance.id,
                name: None,
                kind: LiveObjectKind::new("whiteboard.v1").unwrap(),
                initial_bytes: None,
            },
        )
        .await
        .unwrap();

    let unnamed_b = repo
        .create(
            tenant.id,
            alice.id,
            NewLiveObject {
                plugin_instance_id: instance.id,
                name: None,
                kind: LiveObjectKind::new("whiteboard.v1").unwrap(),
                initial_bytes: None,
            },
        )
        .await
        .unwrap();

    assert_ne!(unnamed_a.id, unnamed_b.id);
    assert!(unnamed_a.name.is_none());

    // Oversized limit is rejected with InvalidRequest.
    let oversized = repo
        .list(
            tenant.id,
            instance.id,
            LiveObjectQuery {
                kind: None,
                after: None,
                limit: NonZeroU16::new(3).unwrap(),
            },
        )
        .await;

    assert!(matches!(
        oversized,
        Err(LiveObjectRepositoryError::InvalidRequest(_))
    ));

    // Pagination.
    let page1 = repo
        .list(
            tenant.id,
            instance.id,
            LiveObjectQuery {
                kind: None,
                after: None,
                limit: NonZeroU16::new(2).unwrap(),
            },
        )
        .await
        .unwrap();

    assert_eq!(page1.objects.len(), 2);
    assert!(page1.next.is_some());
    assert_eq!(page1.objects[0].id, first.id);

    let page2 = repo
        .list(
            tenant.id,
            instance.id,
            LiveObjectQuery {
                kind: None,
                after: page1.next,
                limit: NonZeroU16::new(2).unwrap(),
            },
        )
        .await
        .unwrap();

    assert_eq!(page2.objects.len(), 1);
    assert!(page2.next.is_none());

    // Filtering by kind.
    let filtered = repo
        .list(
            tenant.id,
            instance.id,
            LiveObjectQuery {
                kind: Some(LiveObjectKind::new("doc.v1").unwrap()),
                after: None,
                limit: NonZeroU16::new(2).unwrap(),
            },
        )
        .await
        .unwrap();

    assert_eq!(filtered.objects.len(), 1);
    assert_eq!(filtered.objects[0].id, first.id);

    // Updates, load_updates_after, and compaction.
    let u2 = repo
        .append_update(tenant.id, first.id, alice.id, vec![4, 5])
        .await
        .unwrap();

    let u3 = repo
        .append_update(tenant.id, first.id, bob.id, vec![6, 7, 8, 9])
        .await
        .unwrap();

    assert_eq!(u2.seq, 2);
    assert_eq!(u3.seq, 3);

    let tail = repo
        .load_updates_after(tenant.id, first.id, 1)
        .await
        .unwrap();

    assert_eq!(tail.len(), 2);
    assert_eq!(tail[0].seq, 2);
    assert_eq!(tail[1].seq, 3);

    let state = repo.load_state(tenant.id, first.id).await.unwrap().unwrap();
    assert!(state.snapshot.is_none());
    assert_eq!(state.updates.len(), 3);
    assert_eq!(state.record.latest_seq, 3);

    // Compaction beyond latest_seq fails.
    let bad_compact = repo.compact(tenant.id, first.id, 99, vec![10, 20]).await;

    assert!(matches!(
        bad_compact,
        Err(LiveObjectRepositoryError::InvalidRequest(_))
    ));

    let compacted_size = repo
        .compact(tenant.id, first.id, 2, vec![10, 20, 30, 40])
        .await
        .unwrap();

    assert_eq!(compacted_size, Some(8));

    // Re-compacting at an equal or lower seq is a no-op returning None.
    let noop_compact = repo
        .compact(tenant.id, first.id, 2, vec![1, 2])
        .await
        .unwrap();

    assert_eq!(noop_compact, None);

    let compacted = repo.load_state(tenant.id, first.id).await.unwrap().unwrap();
    assert_eq!(compacted.record.snapshot_seq, 2);
    assert_eq!(compacted.record.byte_size, 8);
    assert_eq!(
        compacted.snapshot.unwrap().snapshot_bytes,
        vec![10, 20, 30, 40]
    );
    assert_eq!(compacted.updates.len(), 1);
    assert_eq!(compacted.updates[0].seq, 3);

    // Explicit delete returns the deleted record and removes it.
    let deleted = repo.delete(tenant.id, unnamed_b.id).await.unwrap();
    assert_eq!(deleted.map(|r| r.id), Some(unnamed_b.id));
    assert!(repo.get(tenant.id, unnamed_b.id).await.unwrap().is_none());

    // Deleting the plugin instance cascades to remaining LiveObjects.
    plugins
        .delete_instance(tenant.id, instance.id)
        .await
        .unwrap();

    assert!(repo.get(tenant.id, first.id).await.unwrap().is_none());
    assert!(repo.get(tenant.id, unnamed_a.id).await.unwrap().is_none());
}

pub async fn installed_plugins_contract(db: &Db) {
    use canopy_server_repositories::plugin::{NewInstalledPlugin, PluginDigest, PluginVersion};

    let tenants = SeaOrmTenantRepository::new(db.clone());
    let users = SeaOrmUserRepository::new(db.clone());
    let plugins = SeaOrmPluginRepository::new(db.clone());

    let tenant_a = super::create_tenant(
        &tenants,
        NewTenant {
            slug: format!("plugins-a-{}", Uuid::new_v4().simple())
                .parse()
                .unwrap(),
            auth: AuthConfig::Disabled,
        },
    )
    .await
    .unwrap();

    let tenant_b = super::create_tenant(
        &tenants,
        NewTenant {
            slug: format!("plugins-b-{}", Uuid::new_v4().simple())
                .parse()
                .unwrap(),
            auth: AuthConfig::Disabled,
        },
    )
    .await
    .unwrap();

    let alice = users
        .create(tenant_a.id, human_user("alice@plugins.test"))
        .await
        .unwrap();

    let bob = users
        .create(tenant_b.id, human_user("bob@plugins.test"))
        .await
        .unwrap();

    let chat_name: PluginName = "@canopy/plugin-chat".parse().unwrap();
    let v1: PluginVersion = "1.0.0".parse().unwrap();
    let v2: PluginVersion = "2.0.0".parse().unwrap();
    let todo_name: PluginName = "todo-plugin".parse().unwrap();

    let digest_a = PluginDigest::new("a".repeat(64)).unwrap();
    let digest_b = PluginDigest::new("b".repeat(64)).unwrap();

    let installed = plugins
        .upsert_installed_plugin(
            tenant_a.id,
            alice.id,
            NewInstalledPlugin {
                name: chat_name.clone(),
                version: v1.clone(),
                display_name: Some("Channel".into()),
                description: Some("Team chat".into()),
                config_schema: Some(json!({ "type": "object" })),
                digest: digest_a.clone(),
            },
        )
        .await
        .unwrap();

    assert_eq!(installed.name, chat_name);
    assert_eq!(installed.version, v1);
    assert_eq!(installed.display_name.as_deref(), Some("Channel"));
    assert_eq!(installed.digest, digest_a);

    // Same digest installed in tenant B increments digest reference count without leaking across tenants.
    plugins
        .upsert_installed_plugin(
            tenant_b.id,
            bob.id,
            NewInstalledPlugin {
                name: todo_name,
                version: v1.clone(),
                display_name: Some("Todo".into()),
                description: None,
                config_schema: None,
                digest: digest_a.clone(),
            },
        )
        .await
        .unwrap();

    assert_eq!(
        plugins
            .count_installed_plugin_digest(&digest_a)
            .await
            .unwrap(),
        2
    );

    // Upserting the same (tenant, name) with a newer version replaces the single installed record.
    let updated = plugins
        .upsert_installed_plugin(
            tenant_a.id,
            alice.id,
            NewInstalledPlugin {
                name: chat_name.clone(),
                version: v2.clone(),
                display_name: Some("Chat Room".into()),
                description: Some("Updated".into()),
                config_schema: None,
                digest: digest_b.clone(),
            },
        )
        .await
        .unwrap();

    assert_eq!(updated.name, chat_name);
    assert_eq!(updated.version, v2);
    assert_eq!(updated.display_name.as_deref(), Some("Chat Room"));
    assert_eq!(updated.digest, digest_b);

    assert_eq!(
        plugins
            .count_installed_plugin_digest(&digest_a)
            .await
            .unwrap(),
        1
    );

    assert_eq!(
        plugins
            .count_installed_plugin_digest(&digest_b)
            .await
            .unwrap(),
        1
    );

    let list_a = plugins.list_installed_plugins(tenant_a.id).await.unwrap();
    assert_eq!(list_a.len(), 1);
    assert_eq!(list_a[0].name, chat_name);
    assert_eq!(list_a[0].version, v2);

    let mut tx = plugins
        .begin_transaction(tenant_a.id, alice.id)
        .await
        .unwrap();
    assert_eq!(tx.list_installed_plugins().await.unwrap().len(), 1);

    assert_eq!(
        tx.get_installed_plugin(&chat_name)
            .await
            .unwrap()
            .map(|p| p.digest),
        Some(digest_b.clone())
    );

    tx.commit().await.unwrap();

    let mut tx = plugins
        .begin_transaction(tenant_a.id, alice.id)
        .await
        .unwrap();

    assert_eq!(
        tx.get_root_plugin_instance().await.unwrap(),
        tenant_a.root_plugin_instance,
    );

    let root_instance = tx
        .create_instance(NewPluginInstance {
            plugin: chat_name.clone(),
            parent: None,
            config: JsonObject::new(),
            metadata: JsonObject::new(),
        })
        .await
        .unwrap();

    tx.set_root_plugin_instance(root_instance.id).await.unwrap();

    assert_eq!(
        tx.get_root_plugin_instance().await.unwrap(),
        root_instance.id,
    );

    tx.commit().await.unwrap();

    assert_eq!(
        tenants
            .get(tenant_a.id)
            .await
            .unwrap()
            .unwrap()
            .root_plugin_instance,
        root_instance.id,
    );

    // Replacing and rolling back leaves the committed root pointer and instance intact.
    let mut tx = plugins
        .begin_transaction(tenant_a.id, alice.id)
        .await
        .unwrap();

    let replaced = tx
        .create_instance(NewPluginInstance {
            plugin: chat_name.clone(),
            parent: None,
            config: JsonObject::new(),
            metadata: JsonObject::new(),
        })
        .await
        .unwrap();

    tx.set_root_plugin_instance(replaced.id).await.unwrap();
    tx.delete_instance(root_instance.id).await.unwrap();
    tx.rollback().await.unwrap();

    assert_eq!(
        tenants
            .get(tenant_a.id)
            .await
            .unwrap()
            .unwrap()
            .root_plugin_instance,
        root_instance.id,
    );

    assert!(
        plugins
            .get_instance(tenant_a.id, replaced.id)
            .await
            .unwrap()
            .is_none()
    );

    assert_eq!(
        plugins
            .count_instances_for_plugin(tenant_a.id, &chat_name)
            .await
            .unwrap(),
        1
    );

    plugins
        .delete_instance(tenant_a.id, root_instance.id)
        .await
        .unwrap();

    assert_eq!(
        plugins
            .count_instances_for_plugin(tenant_a.id, &chat_name)
            .await
            .unwrap(),
        0
    );

    let deleted = plugins
        .delete_installed_plugin(tenant_a.id, &chat_name)
        .await
        .unwrap();

    assert_eq!(deleted.as_ref().map(|p| &p.name), Some(&chat_name));
    assert_eq!(deleted.as_ref().map(|p| &p.version), Some(&v2));

    assert!(
        plugins
            .get_installed_plugin(tenant_a.id, &chat_name)
            .await
            .unwrap()
            .is_none()
    );

    let past = Utc::now() - chrono::Duration::hours(2);
    let recent = Utc::now();
    let cutoff = Utc::now() - chrono::Duration::hours(1);

    plugins.touch_plugin_blob(&digest_a, past).await.unwrap();
    plugins.touch_plugin_blob(&digest_b, past).await.unwrap();

    // `digest_a` is still referenced by tenant_b, while `digest_b` is unreferenced and expired.
    let expired = plugins
        .list_expired_unreferenced_plugin_blobs(cutoff, 10)
        .await
        .unwrap();

    assert_eq!(expired, vec![digest_b.clone()]);

    let mut sweep = plugins.begin_blob_sweep_transaction().await.unwrap();

    assert!(
        !sweep
            .lock_expired_unreferenced(&digest_a, cutoff)
            .await
            .unwrap()
    );

    assert!(
        sweep
            .lock_expired_unreferenced(&digest_b, cutoff)
            .await
            .unwrap()
    );

    sweep.delete_blob_record(&digest_b).await.unwrap();
    sweep.commit().await.unwrap();

    assert!(
        plugins
            .list_expired_unreferenced_plugin_blobs(cutoff, 10)
            .await
            .unwrap()
            .is_empty()
    );

    // Touching an unreferenced blob refreshes its timestamp past the cutoff.
    plugins.touch_plugin_blob(&digest_b, recent).await.unwrap();

    assert!(
        plugins
            .list_expired_unreferenced_plugin_blobs(cutoff, 10)
            .await
            .unwrap()
            .is_empty()
    );

    // Server-wide default plugins are visible across tenants, can be overridden or disabled per tenant,
    // and protect their digests from blob GC.
    let workspace_name: PluginName = "@canopy/plugin-default-contract".parse().unwrap();
    let digest_default = PluginDigest::new("c".repeat(64)).unwrap();
    let digest_override = PluginDigest::new("d".repeat(64)).unwrap();

    plugins
        .touch_plugin_blob(&digest_default, past)
        .await
        .unwrap();

    let default_ws = plugins
        .upsert_default_plugin(NewInstalledPlugin {
            name: workspace_name.clone(),
            version: v1.clone(),
            display_name: Some("Workspace".into()),
            description: Some("Default workspace".into()),
            config_schema: None,
            digest: digest_default.clone(),
        })
        .await
        .unwrap();

    assert_eq!(default_ws.name, workspace_name);
    assert_eq!(default_ws.digest, digest_default);

    // Default plugin protects its blob from expiry and shows up in both tenants.
    assert_eq!(
        plugins
            .count_installed_plugin_digest(&digest_default)
            .await
            .unwrap(),
        1
    );

    assert!(
        plugins
            .list_expired_unreferenced_plugin_blobs(cutoff, 10)
            .await
            .unwrap()
            .is_empty()
    );

    assert_eq!(
        plugins
            .get_installed_plugin(tenant_a.id, &workspace_name)
            .await
            .unwrap()
            .map(|p| p.digest),
        Some(digest_default.clone()),
    );

    // Disabling a default plugin hides it only for tenant_a.
    let mut tx = plugins
        .begin_transaction(tenant_a.id, alice.id)
        .await
        .unwrap();

    tx.disable_default_plugin(&workspace_name).await.unwrap();
    tx.commit().await.unwrap();

    assert!(
        plugins
            .get_installed_plugin(tenant_a.id, &workspace_name)
            .await
            .unwrap()
            .is_none()
    );

    assert_eq!(
        plugins
            .get_installed_plugin(tenant_b.id, &workspace_name)
            .await
            .unwrap()
            .map(|p| p.digest),
        Some(digest_default.clone()),
    );

    // Re-enabling restores visibility of the server default for tenant_a.
    let mut tx = plugins
        .begin_transaction(tenant_a.id, alice.id)
        .await
        .unwrap();

    tx.enable_default_plugin(&workspace_name).await.unwrap();
    tx.commit().await.unwrap();

    assert_eq!(
        plugins
            .get_installed_plugin(tenant_a.id, &workspace_name)
            .await
            .unwrap()
            .map(|p| p.digest),
        Some(digest_default.clone()),
    );

    // Tenant_a creating an instance counts as unoverridden until tenant_a installs an override.
    let ws_inst = plugins
        .create_instance(
            tenant_a.id,
            alice.id,
            NewPluginInstance {
                plugin: workspace_name.clone(),
                parent: None,
                config: JsonObject::new(),
                metadata: JsonObject::new(),
            },
        )
        .await
        .unwrap();

    assert_eq!(
        plugins
            .count_unoverridden_instances_for_default_plugin(&workspace_name)
            .await
            .unwrap(),
        1
    );

    plugins
        .upsert_installed_plugin(
            tenant_a.id,
            alice.id,
            NewInstalledPlugin {
                name: workspace_name.clone(),
                version: v2.clone(),
                display_name: Some("Custom Workspace".into()),
                description: None,
                config_schema: None,
                digest: digest_override.clone(),
            },
        )
        .await
        .unwrap();

    assert_eq!(
        plugins
            .get_installed_plugin(tenant_a.id, &workspace_name)
            .await
            .unwrap()
            .map(|p| p.digest),
        Some(digest_override),
    );

    assert_eq!(
        plugins
            .count_unoverridden_instances_for_default_plugin(&workspace_name)
            .await
            .unwrap(),
        0
    );

    plugins
        .delete_instance(tenant_a.id, ws_inst.id)
        .await
        .unwrap();

    assert!(
        plugins
            .delete_default_plugin(&workspace_name)
            .await
            .unwrap()
            .is_some()
    );
}

pub async fn passkeys_contract(db: &Db) {
    use canopy_server_repositories::passkey::{
        NewPasskeySetupToken, NewUserPasskey, PasskeyRepository, PasskeyRepositoryError,
    };
    use canopy_server_repositories_seaorm::SeaOrmPasskeyRepository;

    let tenants = SeaOrmTenantRepository::new(db.clone());
    let users = SeaOrmUserRepository::new(db.clone());
    let passkeys = SeaOrmPasskeyRepository::new(db.clone());

    let tenant = super::create_tenant(
        &tenants,
        NewTenant {
            slug: "local".parse().unwrap(),
            auth: AuthConfig::Passkey,
        },
    )
    .await
    .unwrap();

    let listed_tenants = tenants.list().await.unwrap();

    assert!(listed_tenants.iter().any(|t| t.id == tenant.id));

    let owner = users
        .create(
            tenant.id,
            NewUser {
                display_name: "Owner".into(),
                role: UserRole::Owner,
                details: UserDetails::Human(HumanDetails {
                    email: "owner@localhost".into(),
                    email_verified: true,
                }),
            },
        )
        .await
        .unwrap();

    let created = passkeys
        .create_passkey(NewUserPasskey {
            tenant_id: tenant.id,
            user_id: owner.id,
            credential_id: vec![1, 2, 3, 4],
            passkey_json: json!({ "counter": 0 }),
        })
        .await
        .unwrap();

    assert_eq!(created.user_id, owner.id);
    assert_eq!(created.last_used_at, None);

    let duplicate = passkeys
        .create_passkey(NewUserPasskey {
            tenant_id: tenant.id,
            user_id: owner.id,
            credential_id: vec![1, 2, 3, 4],
            passkey_json: json!({ "counter": 0 }),
        })
        .await;

    assert!(matches!(
        duplicate,
        Err(PasskeyRepositoryError::DuplicateCredential)
    ));

    let found = passkeys
        .find_passkey_by_credential_id(tenant.id, &[1, 2, 3, 4])
        .await
        .unwrap()
        .unwrap();

    assert_eq!(found.id, created.id);

    let now = Utc::now();

    let updated = passkeys
        .update_passkey(tenant.id, created.id, json!({ "counter": 1 }), now)
        .await
        .unwrap();

    assert_eq!(updated.passkey_json, json!({ "counter": 1 }));
    assert!(updated.last_used_at.is_some());

    let setup_token = passkeys
        .create_setup_token(NewPasskeySetupToken {
            tenant_id: tenant.id,
            user_id: owner.id,
            token_hash: vec![9, 9, 9],
            expires_at: now + Duration::minutes(15),
        })
        .await
        .unwrap();

    let fetched = passkeys
        .get_setup_token_by_hash(&[9, 9, 9])
        .await
        .unwrap()
        .unwrap();

    assert_eq!(fetched.id, setup_token.id);
    assert!(
        passkeys
            .consume_setup_token(setup_token.id, now)
            .await
            .unwrap()
    );
    assert!(
        !passkeys
            .consume_setup_token(setup_token.id, now)
            .await
            .unwrap()
    );

    let expired_token = passkeys
        .create_setup_token(NewPasskeySetupToken {
            tenant_id: tenant.id,
            user_id: owner.id,
            token_hash: vec![8, 8, 8],
            expires_at: now - Duration::seconds(1),
        })
        .await
        .unwrap();

    assert!(
        !passkeys
            .consume_setup_token(expired_token.id, now)
            .await
            .unwrap()
    );

    assert_eq!(passkeys.delete_expired_setup_tokens(now).await.unwrap(), 1);

    // Transaction rollback preserves an unconsumed setup token when credential creation fails.
    let atomic_token = passkeys
        .create_setup_token(NewPasskeySetupToken {
            tenant_id: tenant.id,
            user_id: owner.id,
            token_hash: vec![7, 7, 7],
            expires_at: now + Duration::minutes(15),
        })
        .await
        .unwrap();

    let mut tx = passkeys.begin_transaction().await.unwrap();

    assert!(tx.consume_setup_token(atomic_token.id, now).await.unwrap());

    let dup_in_tx = tx
        .create_passkey(NewUserPasskey {
            tenant_id: tenant.id,
            user_id: owner.id,
            credential_id: vec![1, 2, 3, 4],
            passkey_json: json!({ "counter": 0 }),
        })
        .await;

    assert!(matches!(
        dup_in_tx,
        Err(PasskeyRepositoryError::DuplicateCredential)
    ));

    tx.rollback().await.unwrap();

    let still_unconsumed = passkeys
        .get_setup_token_by_hash(&[7, 7, 7])
        .await
        .unwrap()
        .unwrap();

    assert!(still_unconsumed.consumed_at.is_none());

    let mut tx = passkeys.begin_transaction().await.unwrap();

    assert!(tx.consume_setup_token(atomic_token.id, now).await.unwrap());

    let second = tx
        .create_passkey(NewUserPasskey {
            tenant_id: tenant.id,
            user_id: owner.id,
            credential_id: vec![5, 6, 7, 8],
            passkey_json: json!({ "counter": 0 }),
        })
        .await
        .unwrap();

    tx.commit().await.unwrap();

    let consumed_after_commit = passkeys
        .get_setup_token_by_hash(&[7, 7, 7])
        .await
        .unwrap()
        .unwrap();

    assert!(consumed_after_commit.consumed_at.is_some());

    assert!(
        passkeys
            .delete_passkey(tenant.id, owner.id, created.id)
            .await
            .unwrap()
    );

    assert!(
        passkeys
            .delete_passkey(tenant.id, owner.id, second.id)
            .await
            .unwrap()
    );

    assert!(
        passkeys
            .list_passkeys_for_tenant(tenant.id)
            .await
            .unwrap()
            .is_empty()
    );
}
