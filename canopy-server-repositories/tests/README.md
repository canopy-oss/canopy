# Object repository integration tests

Run `cargo test -p canopy-server-repositories` with a running Docker daemon.
The `testcontainers` fixture pulls `surrealdb/surrealdb:v3.2.4`, starts a fresh
in-memory database for each test, and removes the container afterward. Ports
are assigned dynamically; no local SurrealDB installation or credentials are
required. The first run needs access to the image registry.

For Colima, select its Docker endpoint when running the tests:

```sh
DOCKER_HOST="unix://$HOME/.colima/default/docker.sock" cargo test -p canopy-server-repositories
```

`common/mod.rs` contains backend-independent checks parameterized by
`R: ObjectRepository`. To test another implementation, create an integration test
file that imports `mod common`, constructs that repository in a fixture,
initializes each tenant schema, and calls each contract function with a tenant ID.
Keep the fixture alive until the check completes.
The SurrealDB adapter demonstrates registration of separate named test cases.

Coverage includes put/get round trips, duplicate insert rejection, collection
isolation and range ordering, inclusive/exclusive range bounds, deletion and
missing keys, and live add/modify/remove notifications. Tenant isolation checks
reuse the same key across two tenants and verify independent reads, queries,
deletes, and live notifications. The fixture initializes the schema explicitly
because repository construction no longer performs schema setup.
