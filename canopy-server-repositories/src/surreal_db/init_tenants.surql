USE NS sys_admin DB tenants;

--
-- Tenant repository
--

DEFINE TABLE IF NOT EXISTS tenant SCHEMALESS;

-- Generated tenant identity
DEFINE FIELD IF NOT EXISTS id ON tenant
    TYPE uuid
    DEFAULT rand::uuid();
