# Code style

Use the user repository and its query module as references for Rust formatting:
`canopy-server-repositories/src/surreal_db/user.rs` and
`canopy-server-repositories/src/surreal_db/user/queries.rs`.

Aim for readable code with a little breathing room. Use a single blank line to
separate logical steps: validation, fetching data, changing state, and returning
the result. In particular:

- Separate a completed guard clause from the next operation.
- Separate database calls and other side effects from the final return value.
- Keep closely related assignments together, such as updates to one profile.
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

Use `rustfmt` for indentation and line wrapping, and preserve these intentional
blank lines when editing. Format the files being changed rather than introducing
unrelated formatting changes across the workspace.
