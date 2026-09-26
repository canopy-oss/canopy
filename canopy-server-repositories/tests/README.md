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
file that imports `mod common`, constructs that repository in a fixture, and
calls each contract function. Keep the fixture alive until the check completes.
The SurrealDB adapter demonstrates registration of separate named test cases.

Coverage includes empty reads, multiple-object round trips, room and collection
isolation with reused IDs, edits preserving identity and creation time, missing
edits without inserts, and scoped create/update subscriptions with timeouts.
Fetch ordering and duplicate-store behavior are not prescribed by these checks.
Deletion notifications are not covered because the trait has no delete method.
