use canopy_server_repositories::{
    acp_session::AcpSessionRepositoryError, idempotency::IdempotencyRepositoryError,
    live_object::LiveObjectRepositoryError, passkey::PasskeyRepositoryError,
    plugin::PluginRepositoryError, task::TaskRepositoryError, tenant::TenantRepositoryError,
    users::UserRepositoryError, webhook::WebhookRepositoryError,
};
use sea_orm::{DbErr, RuntimeErr, sqlx::error::DatabaseError};

fn database_error(error: &DbErr) -> Option<&(dyn DatabaseError + 'static)> {
    match error {
        DbErr::Query(RuntimeErr::SqlxError(error)) | DbErr::Exec(RuntimeErr::SqlxError(error)) => {
            error.as_database_error()
        }
        _ => None,
    }
}

pub(crate) fn is_transaction_conflict(error: &DbErr) -> bool {
    let Some(error) = database_error(error) else {
        return false;
    };

    match error.code().as_deref() {
        Some("40001" | "40P01") => true,
        Some(code) => code
            .parse::<i32>()
            .is_ok_and(|code| matches!(code & 0xff, 5 | 6)),
        None => false,
    }
}

pub(crate) fn is_unique_violation(error: &DbErr) -> bool {
    database_error(error).is_some_and(|error| error.is_unique_violation())
}

fn unique(error: &dyn DatabaseError, constraint: &str, columns: &str) -> bool {
    error.is_unique_violation()
        && (error.constraint() == Some(constraint) || error.message().contains(columns))
}

pub(crate) fn tenant_error(error: DbErr) -> TenantRepositoryError {
    if is_transaction_conflict(&error) {
        return TenantRepositoryError::TransactionConflict;
    }

    if let Some(e) = database_error(&error) {
        if unique(e, "tenant_slug", "tenants.slug") {
            return TenantRepositoryError::SlugConflict;
        }

        if e.is_foreign_key_violation() {
            return TenantRepositoryError::NotFound;
        }
    }

    TenantRepositoryError::EngineError(error.into())
}

pub(crate) fn user_error(error: DbErr) -> UserRepositoryError {
    if is_transaction_conflict(&error) {
        return UserRepositoryError::TransactionConflict;
    }

    if let Some(e) = database_error(&error) {
        if unique(e, "user_email", "users.tenant_id, users.email_key") {
            return UserRepositoryError::EmailConflict;
        }

        if unique(
            e,
            "user_identity_issuer_subject",
            "user_identities.tenant_id, user_identities.issuer, user_identities.subject",
        ) || unique(
            e,
            "user_identity_user_issuer",
            "user_identities.tenant_id, user_identities.user_id, user_identities.issuer",
        ) {
            return UserRepositoryError::IdentityConflict;
        }

        if e.is_foreign_key_violation() {
            return UserRepositoryError::NotFound;
        }
    }

    UserRepositoryError::EngineError(error.into())
}

pub(crate) fn plugin_error(error: DbErr) -> PluginRepositoryError {
    if is_transaction_conflict(&error) {
        return PluginRepositoryError::TransactionConflict;
    }

    if database_error(&error).is_some_and(|error| error.is_foreign_key_violation()) {
        return PluginRepositoryError::NotFound;
    }

    PluginRepositoryError::EngineError(error.into())
}

pub(crate) fn acp_session_error(error: DbErr) -> AcpSessionRepositoryError {
    if is_transaction_conflict(&error) {
        return AcpSessionRepositoryError::TransactionConflict;
    }

    if database_error(&error).is_some_and(|error| error.is_foreign_key_violation()) {
        return AcpSessionRepositoryError::NotFound;
    }

    AcpSessionRepositoryError::Storage(error.into())
}

pub(crate) fn webhook_error(error: DbErr) -> WebhookRepositoryError {
    if is_transaction_conflict(&error) {
        return WebhookRepositoryError::TransactionConflict;
    }

    if database_error(&error).is_some_and(|error| error.is_foreign_key_violation()) {
        return WebhookRepositoryError::NotFound;
    }

    WebhookRepositoryError::EngineError(error.into())
}

pub(crate) fn idempotency_error(error: DbErr) -> IdempotencyRepositoryError {
    if is_transaction_conflict(&error) {
        return IdempotencyRepositoryError::TransactionConflict;
    }

    if database_error(&error).is_some_and(|error| error.is_foreign_key_violation()) {
        return IdempotencyRepositoryError::NotFound;
    }

    IdempotencyRepositoryError::Storage(error.into())
}

pub(crate) fn task_error(error: DbErr) -> TaskRepositoryError {
    if is_transaction_conflict(&error) {
        return TaskRepositoryError::TransactionConflict;
    }

    if database_error(&error).is_some_and(|error| error.is_foreign_key_violation()) {
        return TaskRepositoryError::NotFound;
    }

    TaskRepositoryError::Storage(error.into())
}

pub(crate) fn live_object_error(error: DbErr) -> LiveObjectRepositoryError {
    if is_transaction_conflict(&error) {
        return LiveObjectRepositoryError::TransactionConflict;
    }

    if let Some(e) = database_error(&error) {
        if unique(
            e,
            "live_objects_instance_name",
            "live_objects.tenant_id, live_objects.plugin_instance_id, live_objects.name",
        ) {
            return LiveObjectRepositoryError::NameConflict;
        }

        if e.is_foreign_key_violation() {
            return LiveObjectRepositoryError::NotFound;
        }
    }

    LiveObjectRepositoryError::EngineError(error.into())
}

pub(crate) fn passkey_error(error: DbErr) -> PasskeyRepositoryError {
    if let Some(e) = database_error(&error) {
        if unique(
            e,
            "user_passkeys_tenant_credential_id",
            "user_passkeys.tenant_id, user_passkeys.credential_id",
        ) {
            return PasskeyRepositoryError::DuplicateCredential;
        }

        if e.is_foreign_key_violation() {
            return PasskeyRepositoryError::NotFound;
        }
    }

    PasskeyRepositoryError::EngineError(error.into())
}
