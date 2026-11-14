# canopy/todo

A small task list backed entirely by the host storage interface. `just dev`
builds and publishes `canopy/todo:1.0.0`, seeds a root instance for the acme tenant,
and selects it automatically after login. Sign in as tenant `acme`, user `alice`,
password `alice-dev-password`.

The browser UI exercises these calls through the plugin's async server component:

| Action | Storage functions |
| --- | --- |
| Add a task | get, put |
| Complete or reopen a task | get, put |
| Load task details | get |
| List, sort, or refresh | query (limit 100, ascending/descending ID order) |
| Delete a task | delete |

Tasks use the composite collection key `canopy:todo` and the task ID as the range
key. The browser generates UUIDs; the server validates requests and owns the
storage access. Details display the persisted revision and timestamps. Refreshing
the page preserves tasks for the lifetime of the dev database; restarting
`just dev` creates a fresh database.

To build separately:

```sh
cargo run -p canopy-cli -- plugin build --name canopy/todo \
  --manifest-path plugins/todo/Cargo.toml --output /tmp/canopy-todo
```

The integration test runs the real compiled component against a disposable
SurrealDB 3.2 server. It checks CRUD, updates/revisions, query ordering and limits,
validation, and tenant isolation:

```sh
# Terminal 1: use a disposable database, not your regular development server.
surreal start --bind 127.0.0.1:18081 --unauthenticated --no-banner memory

# Terminal 2: use the output directory from the build above.
CANOPY_TODO_COMPONENT=/tmp/canopy-todo/files/server.wasm \
CANOPY_TEST_SURREAL_URL=ws://127.0.0.1:18081 \
  cargo test -p canopy-services --test todo -- --ignored
```

The test creates isolated tenant namespaces; each invocation uses a fresh Wasm
instance, so reads verify database persistence rather than plugin memory.
