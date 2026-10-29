use std::sync::Arc;

use canopy_server_repositories::users::UserRepository;

pub struct AuthService {
    user_repository: Arc<dyn UserRepository + 'static + Send + Sync>,
}

impl AuthService {
    pub fn new(user_repository: Arc<dyn UserRepository + 'static + Send + Sync>) -> Self {
        Self { user_repository }
    }
}
