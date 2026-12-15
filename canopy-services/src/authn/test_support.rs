use std::sync::{Arc, Mutex};

use canopy_server_repositories::session::{MockSessionRepository, Session};

use super::{SessionConfig, SessionService};

pub(super) fn session_tokens() -> Arc<SessionService> {
    let mut repo = MockSessionRepository::new();
    let stored = Arc::new(Mutex::new(None::<Session>));
    let writer = stored.clone();

    repo.expect_create().returning(move |session| {
        *writer.lock().unwrap() = Some(session);

        Ok(())
    });

    repo.expect_find().returning(move |hash| {
        Ok(stored
            .lock()
            .unwrap()
            .clone()
            .filter(|s| s.token_hash == hash))
    });

    repo.expect_delete_expired().returning(|_| Ok(()));

    Arc::new(SessionService::new(Arc::new(repo), SessionConfig::default()).unwrap())
}
