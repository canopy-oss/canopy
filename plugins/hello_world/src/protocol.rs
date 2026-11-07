#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct EchoRequest {
    pub message: String,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct EchoResponse {
    pub message: String,
}
