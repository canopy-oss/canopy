--
-- Object repository
--

DEFINE TABLE IF NOT EXISTS object SCHEMALESS;

-- Collection and range keys
DEFINE FIELD IF NOT EXISTS collection_key ON object TYPE string;
DEFINE FIELD IF NOT EXISTS range_key ON object TYPE option<string>;

-- Timestamps and revision
DEFINE FIELD IF NOT EXISTS created_at ON object
    TYPE datetime
    DEFAULT time::now()
    READONLY;

DEFINE FIELD IF NOT EXISTS updated_at ON object
    TYPE datetime
    VALUE time::now();

DEFINE FIELD IF NOT EXISTS revision ON object
    TYPE int
    DEFAULT 1;

-- Unique object identity
DEFINE INDEX IF NOT EXISTS object_pk_sk
    ON object
    FIELDS pk, sk
    UNIQUE;

--
-- User repository
--

DEFINE TABLE IF NOT EXISTS user SCHEMALESS;

-- Generated user identity
DEFINE FIELD IF NOT EXISTS id ON user
    TYPE uuid
    DEFAULT rand::uuid();

-- OIDC identity
DEFINE FIELD IF NOT EXISTS oidc_issuer ON user TYPE string;
DEFINE FIELD IF NOT EXISTS oidc_subject ON user TYPE string;

-- Creation and profile sync timestamps
DEFINE FIELD IF NOT EXISTS created_at ON user
    TYPE datetime
    DEFAULT time::now()
    READONLY;

DEFINE FIELD IF NOT EXISTS profile_synced_at ON user
    TYPE datetime
    DEFAULT time::now();

-- One user per issuer and subject pair
DEFINE INDEX IF NOT EXISTS user_issuer_subject
    ON user
    FIELDS oidc_issuer, oidc_subject
    UNIQUE;

--
-- Pending login repository
--

DEFINE TABLE IF NOT EXISTS pending_login SCHEMALESS;

-- Login transaction
DEFINE FIELD IF NOT EXISTS state ON pending_login TYPE string;
DEFINE FIELD IF NOT EXISTS nonce ON pending_login TYPE string;
DEFINE FIELD IF NOT EXISTS pkce_verifier ON pending_login TYPE string;
DEFINE FIELD IF NOT EXISTS browser_binding_hash ON pending_login TYPE string;
DEFINE FIELD IF NOT EXISTS expected_issuer ON pending_login TYPE string;
DEFINE FIELD IF NOT EXISTS return_path ON pending_login TYPE string;
DEFINE FIELD IF NOT EXISTS expires_at ON pending_login TYPE datetime;

-- One pending login per state
DEFINE INDEX IF NOT EXISTS pending_login_state
    ON pending_login
    FIELDS state
    UNIQUE;

-- Expired login cleanup
DEFINE INDEX IF NOT EXISTS pending_login_expires_at
    ON pending_login
    FIELDS expires_at;

DEFINE EVENT IF NOT EXISTS pending_login_cleanup ON pending_login
    WHEN $event = "CREATE"
    THEN (
        DELETE pending_login WHERE expires_at <= time::now()
    );
