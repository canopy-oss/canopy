/// Application state shared by all routes, built once in `main`.
///
/// Services will be added here as the application layer takes shape, e.g.:
///
/// ```ignore
/// #[derive(Clone)]
/// pub struct AppState {
///     pub objects: ObjectService,
/// }
/// ```
#[derive(Clone)]
pub struct AppState {
    // Intentionally empty for now.
}

impl AppState {
    /// Construct state and initialize shared resources (DB connections,
    /// service wiring, ...). This is the single place where the
    /// application is assembled.
    pub async fn new() -> anyhow::Result<Self> {
        Ok(Self {})
    }
}
