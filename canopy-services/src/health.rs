#[derive(Clone, Debug, PartialEq)]
pub struct Health {
    pub status: String,
}

pub struct HealthCheckService;

impl HealthCheckService {
    pub fn check(&self) -> Health {
        Health {
            status: "ok".into(),
        }
    }
}
