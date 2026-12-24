mod client;
mod http;
mod rpc;
pub mod services;

pub use canopy_api_client::{self as api, CanopyApi, types as api_types};
pub use canopy_protocol::{CLI_CLIENT_ID, DESKTOP_CLIENT_ID, MOBILE_CLIENT_ID};
pub use client::{CanopyClient, ClientError};
pub use rpc::IdempotencyKey;
#[cfg(not(target_arch = "wasm32"))]
pub use services::oauth::StandardOAuthClient;
pub use services::{
    auth::{
        AccessToken, InvalidTenantSlug, LoginError, LoginService, ProfileName,
        RefreshingTokenProvider, ServerOrigin, StaticTokenProvider, TenantBaseUrl, TokenError,
        TokenProvider,
    },
    credentials::{CredentialStore, CredentialStoreError, Credentials},
    events::{EventConnector, EventSubscription, HostBusEvent, HostLinkState},
    live::{
        LiveConnector, LiveHandleEvent, LiveHandleStream, LiveObjectClient, LiveObjectError,
        LiveOpenSnapshot, LiveSyncState, LiveUndoRedoOutcome,
    },
    oauth::{AuthorizeOptions, OAuthAuthorizationRequest, OAuthBrowser, OAuthClient, OAuthError},
    plugin_files::{PluginFileClient, PluginFileError},
    profiles::{Profile, ProfileStore, ProfileStoreError},
    users::{
        Clock, InMemoryUserCache, InMemoryUserCacheConfig, InstanceUserQuery, PassthroughUserCache,
        SystemClock, UserProfileCache, UserService,
    },
};
