use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use oauth_as::{
    AuthorizationCodeRecord, AuthorizationCodeState, Client, ClientId, ConsentRecord, DeviceGrant,
    DeviceGrantState, IssuedToken, RefreshTokenRecord, RevocationWindow, Storage, StorageError,
    WriteOutcome, device::normalize_user_code,
};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseConnection, DbErr, EntityTrait,
    QueryFilter, sea_query::OnConflict,
};
use serde::{Serialize, de::DeserializeOwned};

use crate::{
    connection::begin_transaction,
    entities::{
        oauth_access_token as token_entity, oauth_authorization_code as code_entity,
        oauth_client as client_entity, oauth_consent as consent_entity,
        oauth_device_grant as device_entity, oauth_refresh_token as refresh_entity,
        oauth_revocation_barrier as barrier_entity,
    },
    error::{is_transaction_conflict, is_unique_violation},
};

/// SeaORM-backed `oauth-as` storage repository for SQLite and PostgreSQL.
#[derive(Clone)]
pub struct SeaOrmOAuthRepository {
    db: DatabaseConnection,
}

impl SeaOrmOAuthRepository {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

impl Storage for SeaOrmOAuthRepository {
    async fn get_client(&self, client_id: &ClientId) -> Result<Option<Arc<Client>>, StorageError> {
        let Some(row) = client_entity::Entity::find_by_id(client_id.as_str().to_owned())
            .one(&self.db)
            .await
            .map_err(storage_err)?
        else {
            return Ok(None);
        };

        Ok(Some(Arc::new(deserialize_json(&row.payload)?)))
    }

    async fn put_client(&self, client: Client) -> Result<(), StorageError> {
        let payload = serialize_json(&client)?;

        let active = client_entity::ActiveModel {
            client_id: Set(client.client_id.as_str().to_owned()),
            payload: Set(payload),
        };

        client_entity::Entity::insert(active)
            .on_conflict(
                OnConflict::column(client_entity::Column::ClientId)
                    .update_column(client_entity::Column::Payload)
                    .to_owned(),
            )
            .exec(&self.db)
            .await
            .map_err(storage_err)?;

        Ok(())
    }

    async fn compare_and_swap_client(
        &self,
        expected: &Client,
        updated: Client,
    ) -> Result<bool, StorageError> {
        let tx = begin_transaction(&self.db).await.map_err(storage_err)?;

        let Some(row) = client_entity::Entity::find_by_id(updated.client_id.as_str().to_owned())
            .one(&tx)
            .await
            .map_err(storage_err)?
        else {
            let _ = tx.rollback().await;

            return Ok(false);
        };

        let live: Client = deserialize_json(&row.payload)?;

        if live != *expected {
            let _ = tx.rollback().await;

            return Ok(false);
        }

        let next_payload = serialize_json(&updated)?;

        let update = client_entity::Entity::update_many()
            .col_expr(
                client_entity::Column::Payload,
                sea_orm::sea_query::Expr::value(next_payload),
            )
            .filter(client_entity::Column::ClientId.eq(updated.client_id.as_str()))
            .filter(client_entity::Column::Payload.eq(row.payload))
            .exec(&tx)
            .await;

        let result = match update {
            Ok(res) => res,
            Err(err) if is_serialization_failure(&err) => {
                let _ = tx.rollback().await;

                return Ok(false);
            }
            Err(err) => {
                let _ = tx.rollback().await;

                return Err(storage_err(err));
            }
        };

        if result.rows_affected == 0 {
            let _ = tx.rollback().await;

            return Ok(false);
        }

        match tx.commit().await {
            Ok(()) => Ok(true),
            Err(err) if is_serialization_failure(&err) => Ok(false),
            Err(err) => Err(storage_err(err)),
        }
    }

    async fn delete_client(
        &self,
        client_id: &ClientId,
        window: RevocationWindow,
    ) -> Result<bool, StorageError> {
        reject_empty_scope("client_id", client_id.as_str())?;

        let tx = begin_transaction(&self.db).await.map_err(storage_err)?;

        record_barrier(&tx, BARRIER_CLIENT, client_id.as_str(), "", window).await?;

        let cid = client_id.as_str();

        token_entity::Entity::delete_many()
            .filter(token_entity::Column::ClientId.eq(cid))
            .exec(&tx)
            .await
            .map_err(storage_err)?;

        refresh_entity::Entity::delete_many()
            .filter(refresh_entity::Column::ClientId.eq(cid))
            .exec(&tx)
            .await
            .map_err(storage_err)?;

        code_entity::Entity::delete_many()
            .filter(code_entity::Column::ClientId.eq(cid))
            .exec(&tx)
            .await
            .map_err(storage_err)?;

        device_entity::Entity::delete_many()
            .filter(device_entity::Column::ClientId.eq(cid))
            .exec(&tx)
            .await
            .map_err(storage_err)?;

        consent_entity::Entity::delete_many()
            .filter(consent_entity::Column::ClientId.eq(cid))
            .exec(&tx)
            .await
            .map_err(storage_err)?;

        let deleted = client_entity::Entity::delete_many()
            .filter(client_entity::Column::ClientId.eq(cid))
            .exec(&tx)
            .await
            .map_err(storage_err)?;

        tx.commit().await.map_err(storage_err)?;

        Ok(deleted.rows_affected > 0)
    }

    async fn put_device_grant(&self, grant: DeviceGrant) -> Result<(), StorageError> {
        let user_code_norm = normalize_user_code(&grant.user_code);
        let subject = device_subject(&grant.state);
        let expires_at_ns = system_time_to_ns(grant.expires_at);
        let payload = serialize_json(&grant)?;

        let active = device_entity::ActiveModel {
            device_code: Set(grant.device_code),
            user_code_norm: Set(user_code_norm),
            client_id: Set(grant.client_id.as_str().to_owned()),
            subject: Set(subject),
            expires_at_ns: Set(expires_at_ns),
            payload: Set(payload),
        };

        device_entity::Entity::insert(active)
            .on_conflict(
                OnConflict::column(device_entity::Column::DeviceCode)
                    .update_columns([
                        device_entity::Column::UserCodeNorm,
                        device_entity::Column::ClientId,
                        device_entity::Column::Subject,
                        device_entity::Column::ExpiresAtNs,
                        device_entity::Column::Payload,
                    ])
                    .to_owned(),
            )
            .exec(&self.db)
            .await
            .map_err(storage_err)?;

        Ok(())
    }

    async fn get_device_grant(
        &self,
        device_code: &str,
    ) -> Result<Option<DeviceGrant>, StorageError> {
        let Some(row) = device_entity::Entity::find_by_id(device_code.to_owned())
            .one(&self.db)
            .await
            .map_err(storage_err)?
        else {
            return Ok(None);
        };

        Ok(Some(deserialize_json(&row.payload)?))
    }

    async fn find_device_grant_by_user_code(
        &self,
        normalized_user_code: &str,
    ) -> Result<Option<DeviceGrant>, StorageError> {
        let Some(row) = device_entity::Entity::find()
            .filter(device_entity::Column::UserCodeNorm.eq(normalized_user_code))
            .one(&self.db)
            .await
            .map_err(storage_err)?
        else {
            return Ok(None);
        };

        Ok(Some(deserialize_json(&row.payload)?))
    }

    async fn take_device_grant(
        &self,
        device_code: &str,
    ) -> Result<Option<DeviceGrant>, StorageError> {
        let deleted = device_entity::Entity::delete_many()
            .filter(device_entity::Column::DeviceCode.eq(device_code))
            .exec_with_returning(&self.db)
            .await
            .map_err(storage_err)?;

        deleted
            .into_iter()
            .next()
            .map(|row| deserialize_json(&row.payload))
            .transpose()
    }

    async fn compare_and_swap_device_grant(
        &self,
        expected: &DeviceGrantState,
        updated: DeviceGrant,
    ) -> Result<bool, StorageError> {
        let tx = begin_transaction(&self.db).await.map_err(storage_err)?;

        let Some(row) = device_entity::Entity::find_by_id(updated.device_code.clone())
            .one(&tx)
            .await
            .map_err(storage_err)?
        else {
            let _ = tx.rollback().await;

            return Ok(false);
        };

        let live: DeviceGrant = deserialize_json(&row.payload)?;

        if live.state != *expected {
            let _ = tx.rollback().await;

            return Ok(false);
        }

        let user_code_norm = normalize_user_code(&updated.user_code);
        let subject = device_subject(&updated.state);
        let expires_at_ns = system_time_to_ns(updated.expires_at);
        let next_payload = serialize_json(&updated)?;

        let update = device_entity::Entity::update_many()
            .col_expr(
                device_entity::Column::UserCodeNorm,
                sea_orm::sea_query::Expr::value(user_code_norm),
            )
            .col_expr(
                device_entity::Column::ClientId,
                sea_orm::sea_query::Expr::value(updated.client_id.as_str().to_owned()),
            )
            .col_expr(
                device_entity::Column::Subject,
                sea_orm::sea_query::Expr::value(subject),
            )
            .col_expr(
                device_entity::Column::ExpiresAtNs,
                sea_orm::sea_query::Expr::value(expires_at_ns),
            )
            .col_expr(
                device_entity::Column::Payload,
                sea_orm::sea_query::Expr::value(next_payload),
            )
            .filter(device_entity::Column::DeviceCode.eq(&updated.device_code))
            .filter(device_entity::Column::Payload.eq(row.payload))
            .exec(&tx)
            .await;

        let result = match update {
            Ok(res) => res,
            Err(err) if is_serialization_failure(&err) => {
                let _ = tx.rollback().await;

                return Ok(false);
            }
            Err(err) => {
                let _ = tx.rollback().await;

                return Err(storage_err(err));
            }
        };

        if result.rows_affected == 0 {
            let _ = tx.rollback().await;

            return Ok(false);
        }

        match tx.commit().await {
            Ok(()) => Ok(true),
            Err(err) if is_serialization_failure(&err) => Ok(false),
            Err(err) => Err(storage_err(err)),
        }
    }

    async fn put_authorization_code(
        &self,
        record: AuthorizationCodeRecord,
    ) -> Result<(), StorageError> {
        let expires_at_ns = system_time_to_ns(record.expires_at);
        let payload = serialize_json(&record)?;

        let active = code_entity::ActiveModel {
            code: Set(record.code),
            client_id: Set(record.client_id.as_str().to_owned()),
            subject: Set(record.subject),
            expires_at_ns: Set(expires_at_ns),
            payload: Set(payload),
        };

        code_entity::Entity::insert(active)
            .on_conflict(
                OnConflict::column(code_entity::Column::Code)
                    .update_columns([
                        code_entity::Column::ClientId,
                        code_entity::Column::Subject,
                        code_entity::Column::ExpiresAtNs,
                        code_entity::Column::Payload,
                    ])
                    .to_owned(),
            )
            .exec(&self.db)
            .await
            .map_err(storage_err)?;

        Ok(())
    }

    async fn compare_and_swap_authorization_code(
        &self,
        expected: &AuthorizationCodeState,
        updated: AuthorizationCodeRecord,
    ) -> Result<bool, StorageError> {
        let tx = begin_transaction(&self.db).await.map_err(storage_err)?;

        let Some(row) = code_entity::Entity::find_by_id(updated.code.clone())
            .one(&tx)
            .await
            .map_err(storage_err)?
        else {
            let _ = tx.rollback().await;

            return Ok(false);
        };

        let live: AuthorizationCodeRecord = deserialize_json(&row.payload)?;

        if live.state != *expected {
            let _ = tx.rollback().await;

            return Ok(false);
        }

        let expires_at_ns = system_time_to_ns(updated.expires_at);
        let next_payload = serialize_json(&updated)?;

        let update = code_entity::Entity::update_many()
            .col_expr(
                code_entity::Column::ClientId,
                sea_orm::sea_query::Expr::value(updated.client_id.as_str().to_owned()),
            )
            .col_expr(
                code_entity::Column::Subject,
                sea_orm::sea_query::Expr::value(updated.subject),
            )
            .col_expr(
                code_entity::Column::ExpiresAtNs,
                sea_orm::sea_query::Expr::value(expires_at_ns),
            )
            .col_expr(
                code_entity::Column::Payload,
                sea_orm::sea_query::Expr::value(next_payload),
            )
            .filter(code_entity::Column::Code.eq(&updated.code))
            .filter(code_entity::Column::Payload.eq(row.payload))
            .exec(&tx)
            .await;

        let result = match update {
            Ok(res) => res,
            Err(err) if is_serialization_failure(&err) => {
                let _ = tx.rollback().await;

                return Ok(false);
            }
            Err(err) => {
                let _ = tx.rollback().await;

                return Err(storage_err(err));
            }
        };

        if result.rows_affected == 0 {
            let _ = tx.rollback().await;

            return Ok(false);
        }

        match tx.commit().await {
            Ok(()) => Ok(true),
            Err(err) if is_serialization_failure(&err) => Ok(false),
            Err(err) => Err(storage_err(err)),
        }
    }

    async fn take_authorization_code(
        &self,
        code: &str,
    ) -> Result<Option<AuthorizationCodeRecord>, StorageError> {
        let deleted = code_entity::Entity::delete_many()
            .filter(code_entity::Column::Code.eq(code))
            .exec_with_returning(&self.db)
            .await
            .map_err(storage_err)?;

        deleted
            .into_iter()
            .next()
            .map(|row| deserialize_json(&row.payload))
            .transpose()
    }

    async fn put_token(&self, token: IssuedToken) -> Result<WriteOutcome, StorageError> {
        let tx = begin_transaction(&self.db).await.map_err(storage_err)?;

        if is_revoked(
            &tx,
            &token.client_id,
            token.family_id.as_deref(),
            token.subject.as_deref(),
            token.grant_established_at,
        )
        .await?
        {
            let _ = tx.rollback().await;

            return Ok(WriteOutcome::RefusedRevoked);
        }

        let expires_at_ns = system_time_to_ns(token.expires_at);
        let payload = serialize_json(&token)?;

        let active = token_entity::ActiveModel {
            access_token: Set(token.access_token),
            client_id: Set(token.client_id.as_str().to_owned()),
            subject: Set(token.subject),
            family_id: Set(token.family_id),
            expires_at_ns: Set(expires_at_ns),
            payload: Set(payload),
        };

        token_entity::Entity::insert(active)
            .on_conflict(
                OnConflict::column(token_entity::Column::AccessToken)
                    .update_columns([
                        token_entity::Column::ClientId,
                        token_entity::Column::Subject,
                        token_entity::Column::FamilyId,
                        token_entity::Column::ExpiresAtNs,
                        token_entity::Column::Payload,
                    ])
                    .to_owned(),
            )
            .exec(&tx)
            .await
            .map_err(storage_err)?;

        tx.commit().await.map_err(storage_err)?;

        Ok(WriteOutcome::Applied)
    }

    async fn get_token(
        &self,
        access_token: &str,
    ) -> Result<Option<Arc<IssuedToken>>, StorageError> {
        let Some(row) = token_entity::Entity::find_by_id(access_token.to_owned())
            .one(&self.db)
            .await
            .map_err(storage_err)?
        else {
            return Ok(None);
        };

        Ok(Some(Arc::new(deserialize_json(&row.payload)?)))
    }

    async fn delete_token(&self, access_token: &str) -> Result<(), StorageError> {
        token_entity::Entity::delete_many()
            .filter(token_entity::Column::AccessToken.eq(access_token))
            .exec(&self.db)
            .await
            .map_err(storage_err)?;

        Ok(())
    }

    async fn put_refresh_token(
        &self,
        record: RefreshTokenRecord,
    ) -> Result<WriteOutcome, StorageError> {
        let tx = begin_transaction(&self.db).await.map_err(storage_err)?;

        if is_revoked(
            &tx,
            &record.client_id,
            Some(&record.family_id),
            record.subject.as_deref(),
            record.grant_established_at,
        )
        .await?
        {
            let _ = tx.rollback().await;

            return Ok(WriteOutcome::RefusedRevoked);
        }

        let expires_at_ns = record.expires_at.map(system_time_to_ns);
        let payload = serialize_json(&record)?;

        let active = refresh_entity::ActiveModel {
            refresh_token: Set(record.refresh_token),
            client_id: Set(record.client_id.as_str().to_owned()),
            subject: Set(record.subject),
            family_id: Set(record.family_id),
            expires_at_ns: Set(expires_at_ns),
            payload: Set(payload),
        };

        refresh_entity::Entity::insert(active)
            .on_conflict(
                OnConflict::column(refresh_entity::Column::RefreshToken)
                    .update_columns([
                        refresh_entity::Column::ClientId,
                        refresh_entity::Column::Subject,
                        refresh_entity::Column::FamilyId,
                        refresh_entity::Column::ExpiresAtNs,
                        refresh_entity::Column::Payload,
                    ])
                    .to_owned(),
            )
            .exec(&tx)
            .await
            .map_err(storage_err)?;

        tx.commit().await.map_err(storage_err)?;

        Ok(WriteOutcome::Applied)
    }

    async fn get_refresh_token(
        &self,
        refresh_token: &str,
    ) -> Result<Option<Arc<RefreshTokenRecord>>, StorageError> {
        let Some(row) = refresh_entity::Entity::find_by_id(refresh_token.to_owned())
            .one(&self.db)
            .await
            .map_err(storage_err)?
        else {
            return Ok(None);
        };

        Ok(Some(Arc::new(deserialize_json(&row.payload)?)))
    }

    async fn rotate_refresh_token(
        &self,
        expected: &RefreshTokenRecord,
        spent: &RefreshTokenRecord,
        access: &IssuedToken,
        next: Option<&RefreshTokenRecord>,
    ) -> Result<bool, StorageError> {
        let tx = begin_transaction(&self.db).await.map_err(storage_err)?;

        let Some(row) = refresh_entity::Entity::find_by_id(expected.refresh_token.clone())
            .one(&tx)
            .await
            .map_err(storage_err)?
        else {
            let _ = tx.rollback().await;

            return Ok(false);
        };

        let live: RefreshTokenRecord = deserialize_json(&row.payload)?;

        if live != *expected
            || is_revoked(
                &tx,
                &expected.client_id,
                Some(&expected.family_id),
                expected.subject.as_deref(),
                expected.grant_established_at,
            )
            .await?
        {
            let _ = tx.rollback().await;

            return Ok(false);
        }

        let spent_payload = serialize_json(spent)?;
        let spent_exp = spent.expires_at.map(system_time_to_ns);

        let update = refresh_entity::Entity::update_many()
            .col_expr(
                refresh_entity::Column::ExpiresAtNs,
                sea_orm::sea_query::Expr::value(spent_exp),
            )
            .col_expr(
                refresh_entity::Column::Payload,
                sea_orm::sea_query::Expr::value(spent_payload),
            )
            .filter(refresh_entity::Column::RefreshToken.eq(&spent.refresh_token))
            .filter(refresh_entity::Column::Payload.eq(row.payload))
            .exec(&tx)
            .await;

        let result = match update {
            Ok(res) => res,
            Err(err) if is_serialization_failure(&err) => {
                let _ = tx.rollback().await;

                return Ok(false);
            }
            Err(err) => {
                let _ = tx.rollback().await;

                return Err(storage_err(err));
            }
        };

        if result.rows_affected == 0 {
            let _ = tx.rollback().await;

            return Ok(false);
        }

        let access_payload = serialize_json(access)?;

        let access_active = token_entity::ActiveModel {
            access_token: Set(access.access_token.clone()),
            client_id: Set(access.client_id.as_str().to_owned()),
            subject: Set(access.subject.clone()),
            family_id: Set(access.family_id.clone()),
            expires_at_ns: Set(system_time_to_ns(access.expires_at)),
            payload: Set(access_payload),
        };

        token_entity::Entity::insert(access_active)
            .on_conflict(
                OnConflict::column(token_entity::Column::AccessToken)
                    .update_columns([
                        token_entity::Column::ClientId,
                        token_entity::Column::Subject,
                        token_entity::Column::FamilyId,
                        token_entity::Column::ExpiresAtNs,
                        token_entity::Column::Payload,
                    ])
                    .to_owned(),
            )
            .exec(&tx)
            .await
            .map_err(storage_err)?;

        if let Some(next) = next {
            let next_payload = serialize_json(next)?;

            let next_active = refresh_entity::ActiveModel {
                refresh_token: Set(next.refresh_token.clone()),
                client_id: Set(next.client_id.as_str().to_owned()),
                subject: Set(next.subject.clone()),
                family_id: Set(next.family_id.clone()),
                expires_at_ns: Set(next.expires_at.map(system_time_to_ns)),
                payload: Set(next_payload),
            };

            refresh_entity::Entity::insert(next_active)
                .on_conflict(
                    OnConflict::column(refresh_entity::Column::RefreshToken)
                        .update_columns([
                            refresh_entity::Column::ClientId,
                            refresh_entity::Column::Subject,
                            refresh_entity::Column::FamilyId,
                            refresh_entity::Column::ExpiresAtNs,
                            refresh_entity::Column::Payload,
                        ])
                        .to_owned(),
                )
                .exec(&tx)
                .await
                .map_err(storage_err)?;
        }

        match tx.commit().await {
            Ok(()) => Ok(true),
            Err(err) if is_serialization_failure(&err) => Ok(false),
            Err(err) => Err(storage_err(err)),
        }
    }

    async fn take_refresh_token(
        &self,
        refresh_token: &str,
    ) -> Result<Option<RefreshTokenRecord>, StorageError> {
        let deleted = refresh_entity::Entity::delete_many()
            .filter(refresh_entity::Column::RefreshToken.eq(refresh_token))
            .exec_with_returning(&self.db)
            .await
            .map_err(storage_err)?;

        deleted
            .into_iter()
            .next()
            .map(|row| deserialize_json(&row.payload))
            .transpose()
    }

    async fn revoke_token_family(
        &self,
        family_id: &str,
        window: RevocationWindow,
    ) -> Result<u64, StorageError> {
        reject_empty_scope("family_id", family_id)?;

        let tx = begin_transaction(&self.db).await.map_err(storage_err)?;

        record_barrier(&tx, BARRIER_FAMILY, family_id, "", window).await?;

        let tokens = token_entity::Entity::delete_many()
            .filter(token_entity::Column::FamilyId.eq(family_id))
            .exec(&tx)
            .await
            .map_err(storage_err)?
            .rows_affected;

        let refresh = refresh_entity::Entity::delete_many()
            .filter(refresh_entity::Column::FamilyId.eq(family_id))
            .exec(&tx)
            .await
            .map_err(storage_err)?
            .rows_affected;

        tx.commit().await.map_err(storage_err)?;

        Ok(tokens + refresh)
    }

    async fn put_consent(&self, record: ConsentRecord) -> Result<(), StorageError> {
        let payload = serialize_json(&record)?;

        let tx = begin_transaction(&self.db).await.map_err(storage_err)?;

        // Ensure at most one live consent per (client_id, subject) pair when replacing unconditionally.
        consent_entity::Entity::delete_many()
            .filter(consent_entity::Column::ClientId.eq(record.client_id.as_str()))
            .filter(consent_entity::Column::Subject.eq(record.subject.as_ref()))
            .filter(consent_entity::Column::ConsentId.ne(record.consent_id.as_ref()))
            .exec(&tx)
            .await
            .map_err(storage_err)?;

        let active = consent_entity::ActiveModel {
            consent_id: Set(record.consent_id.to_string()),
            client_id: Set(record.client_id.as_str().to_owned()),
            subject: Set(record.subject.to_string()),
            payload: Set(payload),
        };

        consent_entity::Entity::insert(active)
            .on_conflict(
                OnConflict::column(consent_entity::Column::ConsentId)
                    .update_columns([
                        consent_entity::Column::ClientId,
                        consent_entity::Column::Subject,
                        consent_entity::Column::Payload,
                    ])
                    .to_owned(),
            )
            .exec(&tx)
            .await
            .map_err(storage_err)?;

        tx.commit().await.map_err(storage_err)?;

        Ok(())
    }

    async fn compare_and_swap_consent(
        &self,
        expected: Option<&ConsentRecord>,
        updated: ConsentRecord,
    ) -> Result<bool, StorageError> {
        let tx = begin_transaction(&self.db).await.map_err(storage_err)?;

        let current = consent_entity::Entity::find()
            .filter(consent_entity::Column::ClientId.eq(updated.client_id.as_str()))
            .filter(consent_entity::Column::Subject.eq(updated.subject.as_ref()))
            .one(&tx)
            .await
            .map_err(storage_err)?;

        let next_payload = serialize_json(&updated)?;

        match (current, expected) {
            (Some(row), Some(expected)) => {
                let live: ConsentRecord = deserialize_json(&row.payload)?;

                if live != *expected {
                    let _ = tx.rollback().await;

                    return Ok(false);
                }

                let update = consent_entity::Entity::update_many()
                    .col_expr(
                        consent_entity::Column::ConsentId,
                        sea_orm::sea_query::Expr::value(updated.consent_id.to_string()),
                    )
                    .col_expr(
                        consent_entity::Column::Payload,
                        sea_orm::sea_query::Expr::value(next_payload),
                    )
                    .filter(consent_entity::Column::ConsentId.eq(&row.consent_id))
                    .filter(consent_entity::Column::Payload.eq(row.payload))
                    .exec(&tx)
                    .await;

                let result = match update {
                    Ok(res) => res,
                    Err(err) if is_serialization_failure(&err) => {
                        let _ = tx.rollback().await;

                        return Ok(false);
                    }
                    Err(err) => {
                        let _ = tx.rollback().await;

                        return Err(storage_err(err));
                    }
                };

                if result.rows_affected == 0 {
                    let _ = tx.rollback().await;

                    return Ok(false);
                }
            }
            (None, None) => {
                let active = consent_entity::ActiveModel {
                    consent_id: Set(updated.consent_id.to_string()),
                    client_id: Set(updated.client_id.as_str().to_owned()),
                    subject: Set(updated.subject.to_string()),
                    payload: Set(next_payload),
                };

                match consent_entity::Entity::insert(active).exec(&tx).await {
                    Ok(_) => {}
                    Err(err) if is_unique_violation(&err) || is_serialization_failure(&err) => {
                        let _ = tx.rollback().await;

                        return Ok(false);
                    }
                    Err(err) => {
                        let _ = tx.rollback().await;

                        return Err(storage_err(err));
                    }
                }
            }
            _ => {
                let _ = tx.rollback().await;

                return Ok(false);
            }
        }

        match tx.commit().await {
            Ok(()) => Ok(true),
            Err(err) if is_serialization_failure(&err) => Ok(false),
            Err(err) => Err(storage_err(err)),
        }
    }

    async fn get_consent(
        &self,
        consent_id: &str,
    ) -> Result<Option<Arc<ConsentRecord>>, StorageError> {
        let Some(row) = consent_entity::Entity::find_by_id(consent_id.to_owned())
            .one(&self.db)
            .await
            .map_err(storage_err)?
        else {
            return Ok(None);
        };

        Ok(Some(Arc::new(deserialize_json(&row.payload)?)))
    }

    async fn find_consent(
        &self,
        client_id: &ClientId,
        subject: &str,
    ) -> Result<Option<Arc<ConsentRecord>>, StorageError> {
        let Some(row) = consent_entity::Entity::find()
            .filter(consent_entity::Column::ClientId.eq(client_id.as_str()))
            .filter(consent_entity::Column::Subject.eq(subject))
            .one(&self.db)
            .await
            .map_err(storage_err)?
        else {
            return Ok(None);
        };

        Ok(Some(Arc::new(deserialize_json(&row.payload)?)))
    }

    async fn consents_for_subject(
        &self,
        subject: &str,
    ) -> Result<Vec<Arc<ConsentRecord>>, StorageError> {
        let rows = consent_entity::Entity::find()
            .filter(consent_entity::Column::Subject.eq(subject))
            .all(&self.db)
            .await
            .map_err(storage_err)?;

        rows.into_iter()
            .map(|row| deserialize_json(&row.payload).map(Arc::new))
            .collect()
    }

    async fn revoke_consent(
        &self,
        consent_id: &str,
        window: RevocationWindow,
    ) -> Result<u64, StorageError> {
        let tx = begin_transaction(&self.db).await.map_err(storage_err)?;

        let Some(row) = consent_entity::Entity::find_by_id(consent_id.to_owned())
            .one(&tx)
            .await
            .map_err(storage_err)?
        else {
            let _ = tx.rollback().await;

            return Ok(0);
        };

        reject_empty_scope("client_id", &row.client_id)?;
        reject_empty_scope("subject", &row.subject)?;

        consent_entity::Entity::delete_many()
            .filter(consent_entity::Column::ConsentId.eq(consent_id))
            .exec(&tx)
            .await
            .map_err(storage_err)?;

        record_barrier(&tx, BARRIER_CONSENT, &row.client_id, &row.subject, window).await?;

        let tokens = token_entity::Entity::delete_many()
            .filter(token_entity::Column::ClientId.eq(&row.client_id))
            .filter(token_entity::Column::Subject.eq(&row.subject))
            .exec(&tx)
            .await
            .map_err(storage_err)?
            .rows_affected;

        let refresh = refresh_entity::Entity::delete_many()
            .filter(refresh_entity::Column::ClientId.eq(&row.client_id))
            .filter(refresh_entity::Column::Subject.eq(&row.subject))
            .exec(&tx)
            .await
            .map_err(storage_err)?
            .rows_affected;

        let codes = code_entity::Entity::delete_many()
            .filter(code_entity::Column::ClientId.eq(&row.client_id))
            .filter(code_entity::Column::Subject.eq(&row.subject))
            .exec(&tx)
            .await
            .map_err(storage_err)?
            .rows_affected;

        let devices = device_entity::Entity::delete_many()
            .filter(device_entity::Column::ClientId.eq(&row.client_id))
            .filter(device_entity::Column::Subject.eq(&row.subject))
            .exec(&tx)
            .await
            .map_err(storage_err)?
            .rows_affected;

        tx.commit().await.map_err(storage_err)?;

        Ok(tokens + refresh + codes + devices)
    }

    async fn sweep_expired(&self, now: SystemTime) -> Result<u64, StorageError> {
        let now_ns = system_time_to_ns(now);

        let devices = device_entity::Entity::delete_many()
            .filter(device_entity::Column::ExpiresAtNs.lte(now_ns))
            .exec(&self.db)
            .await
            .map_err(storage_err)?
            .rows_affected;

        let codes = code_entity::Entity::delete_many()
            .filter(code_entity::Column::ExpiresAtNs.lte(now_ns))
            .exec(&self.db)
            .await
            .map_err(storage_err)?
            .rows_affected;

        let tokens = token_entity::Entity::delete_many()
            .filter(token_entity::Column::ExpiresAtNs.lte(now_ns))
            .exec(&self.db)
            .await
            .map_err(storage_err)?
            .rows_affected;

        let refresh = refresh_entity::Entity::delete_many()
            .filter(refresh_entity::Column::ExpiresAtNs.lte(now_ns))
            .exec(&self.db)
            .await
            .map_err(storage_err)?
            .rows_affected;

        let barriers = barrier_entity::Entity::delete_many()
            .filter(barrier_entity::Column::UntilNs.lte(now_ns))
            .exec(&self.db)
            .await
            .map_err(storage_err)?
            .rows_affected;

        Ok(devices + codes + tokens + refresh + barriers)
    }
}

const BARRIER_CLIENT: &str = "client";
const BARRIER_FAMILY: &str = "family";
const BARRIER_CONSENT: &str = "consent";

fn storage_err(error: impl std::fmt::Display) -> StorageError {
    StorageError::new(error.to_string())
}

fn is_serialization_failure(err: &DbErr) -> bool {
    is_transaction_conflict(err)
}

fn system_time_to_ns(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_nanos()).unwrap_or(i64::MAX),
        Err(_) => 0,
    }
}

fn serialize_json<T: Serialize>(value: &T) -> Result<String, StorageError> {
    serde_json::to_string(value).map_err(storage_err)
}

fn deserialize_json<T: DeserializeOwned>(raw: &str) -> Result<T, StorageError> {
    serde_json::from_str(raw).map_err(storage_err)
}

fn reject_empty_scope(what: &str, value: &str) -> Result<(), StorageError> {
    if value.is_empty() {
        return Err(StorageError::new(format!("{what} must not be empty")));
    }

    Ok(())
}

fn device_subject(state: &DeviceGrantState) -> Option<String> {
    match state {
        DeviceGrantState::Approved { subject } => Some(subject.clone()),
        _ => None,
    }
}

async fn record_barrier<C: ConnectionTrait>(
    conn: &C,
    kind: &str,
    scope_a: &str,
    scope_b: &str,
    window: RevocationWindow,
) -> Result<(), StorageError> {
    let recorded_at_ns = system_time_to_ns(window.recorded_at);
    let until_ns = system_time_to_ns(window.until);

    let existing = barrier_entity::Entity::find_by_id((
        kind.to_owned(),
        scope_a.to_owned(),
        scope_b.to_owned(),
    ))
    .one(conn)
    .await
    .map_err(storage_err)?;

    let (merged_recorded, merged_until) = match existing {
        Some(row) => (
            row.recorded_at_ns.max(recorded_at_ns),
            row.until_ns.max(until_ns),
        ),
        None => (recorded_at_ns, until_ns),
    };

    let active = barrier_entity::ActiveModel {
        kind: Set(kind.to_owned()),
        scope_a: Set(scope_a.to_owned()),
        scope_b: Set(scope_b.to_owned()),
        recorded_at_ns: Set(merged_recorded),
        until_ns: Set(merged_until),
    };

    barrier_entity::Entity::insert(active)
        .on_conflict(
            OnConflict::columns([
                barrier_entity::Column::Kind,
                barrier_entity::Column::ScopeA,
                barrier_entity::Column::ScopeB,
            ])
            .update_columns([
                barrier_entity::Column::RecordedAtNs,
                barrier_entity::Column::UntilNs,
            ])
            .to_owned(),
        )
        .exec(conn)
        .await
        .map_err(storage_err)?;

    Ok(())
}

async fn is_revoked<C: ConnectionTrait>(
    conn: &C,
    client_id: &ClientId,
    family_id: Option<&str>,
    subject: Option<&str>,
    grant_established_at: SystemTime,
) -> Result<bool, StorageError> {
    let established_ns = system_time_to_ns(grant_established_at);

    let client_barrier = barrier_entity::Entity::find_by_id((
        BARRIER_CLIENT.to_owned(),
        client_id.as_str().to_owned(),
        String::new(),
    ))
    .one(conn)
    .await
    .map_err(storage_err)?;

    if let Some(barrier) = client_barrier {
        if established_ns <= barrier.recorded_at_ns {
            return Ok(true);
        }

        let client_exists = client_entity::Entity::find_by_id(client_id.as_str().to_owned())
            .one(conn)
            .await
            .map_err(storage_err)?
            .is_some();

        if !client_exists {
            return Ok(true);
        }
    }

    if let Some(subject) = subject {
        let consent_barrier = barrier_entity::Entity::find_by_id((
            BARRIER_CONSENT.to_owned(),
            client_id.as_str().to_owned(),
            subject.to_owned(),
        ))
        .one(conn)
        .await
        .map_err(storage_err)?;

        if let Some(barrier) = consent_barrier
            && established_ns <= barrier.recorded_at_ns
        {
            return Ok(true);
        }
    }

    if let Some(family_id) = family_id {
        let family_barrier = barrier_entity::Entity::find_by_id((
            BARRIER_FAMILY.to_owned(),
            family_id.to_owned(),
            String::new(),
        ))
        .one(conn)
        .await
        .map_err(storage_err)?;

        if family_barrier.is_some() {
            return Ok(true);
        }
    }

    Ok(false)
}
