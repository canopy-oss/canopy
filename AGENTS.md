# Code style

Use the user repository and its query module as references for Rust formatting:
`canopy-server-repositories-seaorm/src/user.rs` and
`canopy-server-repositories-seaorm/src/user/queries.rs`.

Aim for readable code with a little breathing room. Use a single blank line to
separate logical steps: validation, fetching data, changing state, and returning
the result. In particular:

- Separate a completed guard clause from the next operation.
- Separate database calls and other side effects from the final return value.
- Separate every multiline statement from adjacent statements with a single
  blank line, including assertions, assignments, chained calls, and struct or
  collection initializations. Apply this consistently in production code and
  tests, even when the statements are closely related.
- Keep closely related single-line assignments together, such as updates to one
  profile.
- Keep comments attached to the code they explain; put the separating blank line
  before the comment.
- Keep short forwarding methods compact. A one-expression body needs no padding.
- Use one blank line between functions and other items, with no blank lines just
  inside opening or closing braces and no runs of multiple blank lines.

For example:

```rust
let user = repository.create(profile).await?;

repository.create_identity(user.id, identity).await?;

// Return the revision produced by the identity write.
Ok(repository
    .get(user.id)
    .await?
    .ok_or(UserRepositoryError::NotFound)?)
```

For multiline statements, use spacing like this:

```rust
let config = Config::new(
    config_data,
    CONFIG_MEDIA_TYPE.to_owned(),
    None,
);

let manifest = build_manifest(&config);

assert_eq!(
    manifest.config.media_type,
    CONFIG_MEDIA_TYPE,
);

assert_eq!(manifest.layers.len(), 1);
```

Do not add padding just inside blocks or between arguments of a single statement.
Keep any leading comment attached to its statement.

Use `rustfmt` for indentation and line wrapping, and preserve these intentional
blank lines when editing. Format the files being changed rather than introducing
unrelated formatting changes across the workspace.

# Comments

- Comments must state only the concrete definition of the item (what it is or
  what it does), with no prose explaining the reasoning or motivation behind it.
- Keep comments dry and concise, like public-facing API documentation, without
  exposing internal implementation details.

# Module organization

- Place traits and the structs and enums that support them directly at the
  module root (such as `lib.rs`), keeping concrete implementations in submodules.
- Do not use `mod.rs`; use `name_of_module.rs` with
  `name_of_module/submodule.rs` instead (except where Cargo requires
  `tests/common/mod.rs` for shared integration test helpers).

# Error handling

- Use `thiserror` for structured error enums and `anyhow` for opaque error
  payloads.
- Keep `thiserror` variants opaque by wrapping `anyhow::Error` unless a caller
  needs to branch on or handle a specific variant differently. Do not add a
  separate variant for every underlying error type.

# Conversions

- Prefer `From` and `TryFrom` trait implementations over standalone conversion
  helper functions whenever orphan rules allow.
