DEFINE TABLE IF NOT EXISTS object SCHEMALESS;

DEFINE FIELD IF NOT EXISTS collection_key ON object TYPE string;
DEFINE FIELD IF NOT EXISTS range_key ON object TYPE option<string>;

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

DEFINE INDEX IF NOT EXISTS object_pk_sk
    ON object
    FIELDS pk, sk
    UNIQUE;
