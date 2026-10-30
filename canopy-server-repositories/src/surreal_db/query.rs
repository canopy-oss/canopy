//! The SDK's client and transaction share builder types, but not a common execution trait.
use std::borrow::Cow;

use surrealdb::{
    Surreal,
    engine::remote::ws::Client,
    method::{Create, Delete, Insert, Query, Select, Transaction, Update, Upsert},
    opt::{CreateResource, IntoResource},
};

/// Statically dispatched SDK builder interface shared by repository implementations.
#[allow(dead_code)] // Keep the CRUD superset available to shared repository implementations.
pub(super) trait SurrealQuery: Send + Sync {
    fn query<'a>(&'a self, query: impl Into<Cow<'a, str>>) -> Query<'a, Client>;
    fn create<R>(&self, resource: impl CreateResource<R>) -> Create<'_, Client, R>;
    fn insert<R>(&self, resource: impl IntoResource<R>) -> Insert<'_, Client, R>;
    fn upsert<R>(&self, resource: impl IntoResource<R>) -> Upsert<'_, Client, R>;
    fn select<R>(&self, resource: impl IntoResource<R>) -> Select<'_, Client, R>;
    fn update<R>(&self, resource: impl IntoResource<R>) -> Update<'_, Client, R>;
    fn delete<R>(&self, resource: impl IntoResource<R>) -> Delete<'_, Client, R>;
}

pub(super) struct ClientQuery(pub Surreal<Client>);
pub(super) struct TransactionQuery(pub Transaction<Client>);

macro_rules! impl_query {
    ($wrapper:ty) => {
        impl SurrealQuery for $wrapper {
            fn query<'a>(&'a self, query: impl Into<Cow<'a, str>>) -> Query<'a, Client> {
                self.0.query(query)
            }
            fn create<R>(&self, resource: impl CreateResource<R>) -> Create<'_, Client, R> {
                self.0.create(resource)
            }
            fn insert<R>(&self, resource: impl IntoResource<R>) -> Insert<'_, Client, R> {
                self.0.insert(resource)
            }
            fn upsert<R>(&self, resource: impl IntoResource<R>) -> Upsert<'_, Client, R> {
                self.0.upsert(resource)
            }
            fn select<R>(&self, resource: impl IntoResource<R>) -> Select<'_, Client, R> {
                self.0.select(resource)
            }
            fn update<R>(&self, resource: impl IntoResource<R>) -> Update<'_, Client, R> {
                self.0.update(resource)
            }
            fn delete<R>(&self, resource: impl IntoResource<R>) -> Delete<'_, Client, R> {
                self.0.delete(resource)
            }
        }
    };
}

impl_query!(ClientQuery);
impl_query!(TransactionQuery);
