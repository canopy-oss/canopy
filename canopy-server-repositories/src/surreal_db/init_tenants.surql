USE NS sys_admin DB tenants;

--
-- Tenant repository
--

DEFINE TABLE IF NOT EXISTS tenant SCHEMALESS;

-- Generated tenant identity
DEFINE FIELD IF NOT EXISTS id ON tenant
    TYPE uuid
    DEFAULT rand::uuid();

DEFINE FIELD IF NOT EXISTS slug ON tenant TYPE string
    ASSERT $value = string::lowercase($value)
        AND string::len($value) >= 1 AND string::len($value) <= 63
        AND $value = /^[a-z0-9]([a-z0-9-]*[a-z0-9])?$/;

DEFINE FIELD IF NOT EXISTS root_plugin_instance ON tenant TYPE option<record<plugin_instance>>;

DEFINE INDEX IF NOT EXISTS tenant_slug ON tenant FIELDS slug UNIQUE;
