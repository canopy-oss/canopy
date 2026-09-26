DEFINE TABLE IF NOT EXISTS objects SCHEMALESS;

DEFINE FIELD IF NOT EXISTS author
    ON TABLE objects
    TYPE UUID;

DEFINE FIELD IF NOT EXISTS created_at
    ON TABLE objects
    TYPE datetime
    DEFAULT time::now()
    READONLY;

DEFINE FIELD IF NOT EXISTS updated_at
    ON TABLE objects
    TYPE datetime
    VALUE time::now();

DEFINE FIELD IF NOT EXISTS value
    ON TABLE objects
    TYPE object;
