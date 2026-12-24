//! Shared LiveObject domain types and CBOR binary WebSocket wire protocol.

use serde::{Deserialize, Serialize};

use crate::UserId;

mod kind;
mod name;

pub use kind::{InvalidLiveObjectKind, LiveObjectKind};
pub use name::{InvalidLiveObjectName, LiveObjectName};

/// Wire protocol version prefix for binary `/api/live/{id}/ws` WebSocket frames.
pub const LIVE_PROTOCOL_VERSION: u8 = 1;

/// Binary WebSocket framing errors for `/api/live/{id}/ws`.
#[derive(Debug, thiserror::Error)]
pub enum LiveFrameError {
    #[error("empty live protocol frame")]
    Empty,
    #[error("unsupported live protocol version: {0}")]
    UnsupportedVersion(u8),
    #[error("invalid live protocol payload: {0}")]
    Codec(#[source] anyhow::Error),
}

/// Inbound client command over a `/api/live/{id}/ws` binary WebSocket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LiveClientMessage {
    Sync {
        #[serde(with = "serde_bytes")]
        version_vector: Vec<u8>,
    },
    Update {
        client_tx_id: u32,
        #[serde(with = "serde_bytes")]
        payload: Vec<u8>,
    },
    Presence {
        #[serde(with = "serde_bytes")]
        payload: Vec<u8>,
    },
}

/// Initial state delivery strategy returned when syncing a LiveObject.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LiveOpenSync {
    Inline {
        #[serde(with = "serde_bytes")]
        bytes: Vec<u8>,
        reset: bool,
    },
    FetchHttp {
        snapshot_seq: u64,
        reset: bool,
    },
}

/// Reason a server terminated a client's LiveObject connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LiveCloseReason {
    AccessRevoked,
    Deleted,
    Evicted,
    ServerShutdown,
}

/// Structured error codes sent over `/api/live/{id}/ws`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LiveErrorCode {
    Unauthorized,
    Forbidden,
    ReadOnly,
    NotFound,
    InvalidUpdate,
    LimitExceeded,
    RateLimited,
    Internal,
}

/// Outbound server message over a `/api/live/{id}/ws` binary WebSocket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LiveServerMessage {
    Synced {
        writable: bool,
        seq: u64,
        sync: LiveOpenSync,
        #[serde(with = "serde_bytes")]
        presence: Vec<u8>,
    },
    Update {
        seq: u64,
        author_id: UserId,
        #[serde(with = "serde_bytes")]
        payload: Vec<u8>,
    },
    Ack {
        client_tx_id: u32,
        seq: u64,
    },
    Presence {
        user_id: UserId,
        client_id: u64,
        #[serde(with = "serde_bytes")]
        payload: Vec<u8>,
    },
    AccessUpdated {
        writable: bool,
    },
    Closed {
        reason: LiveCloseReason,
    },
    Error {
        client_tx_id: Option<u32>,
        code: LiveErrorCode,
        message: String,
    },
}

/// Serializes a `/api/live/{id}/ws` protocol message into a version-prefixed CBOR frame.
pub fn encode_frame<T: Serialize>(message: &T) -> Result<Vec<u8>, LiveFrameError> {
    let mut frame = vec![LIVE_PROTOCOL_VERSION];

    ciborium::into_writer(message, &mut frame)
        .map_err(|error| LiveFrameError::Codec(error.into()))?;

    Ok(frame)
}

/// Decodes a version-prefixed CBOR `/api/live/{id}/ws` WebSocket frame.
pub fn decode_frame<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> Result<T, LiveFrameError> {
    let Some((&version, mut payload)) = bytes.split_first() else {
        return Err(LiveFrameError::Empty);
    };

    if version != LIVE_PROTOCOL_VERSION {
        return Err(LiveFrameError::UnsupportedVersion(version));
    }

    let message =
        ciborium::from_reader(&mut payload).map_err(|error| LiveFrameError::Codec(error.into()))?;

    if !payload.is_empty() {
        return Err(LiveFrameError::Codec(anyhow::anyhow!(
            "trailing bytes after live protocol frame"
        )));
    }

    Ok(message)
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    #[test]
    fn binary_frames_round_trip_and_reject_bad_versions() {
        let user_id = UserId::from(Uuid::from_u128(99));

        let client_msg = LiveClientMessage::Update {
            client_tx_id: 7,
            payload: vec![0x00, 0x80, 0xfe, 0xff],
        };

        let encoded = encode_frame(&client_msg).unwrap();

        assert_eq!(encoded[0], LIVE_PROTOCOL_VERSION);

        assert_eq!(
            decode_frame::<LiveClientMessage>(&encoded).unwrap(),
            client_msg,
        );

        let mut with_trailing = encoded.clone();
        with_trailing.push(0x00);

        assert!(matches!(
            decode_frame::<LiveClientMessage>(&with_trailing),
            Err(LiveFrameError::Codec(_)),
        ));

        let server_msg = LiveServerMessage::Update {
            seq: 12,
            author_id: user_id,
            payload: vec![9, 8, 7],
        };

        let encoded_server = encode_frame(&server_msg).unwrap();

        assert_eq!(
            decode_frame::<LiveServerMessage>(&encoded_server).unwrap(),
            server_msg,
        );

        assert!(matches!(
            decode_frame::<LiveClientMessage>(&[]),
            Err(LiveFrameError::Empty),
        ));

        assert!(matches!(
            decode_frame::<LiveClientMessage>(&[99, 1, 2]),
            Err(LiveFrameError::UnsupportedVersion(99)),
        ));
    }

    #[test]
    fn encodes_binary_payloads_compactly_as_cbor_byte_strings() {
        let payload = vec![0xab; 1024];

        let message = LiveClientMessage::Update {
            client_tx_id: 1,
            payload: payload.clone(),
        };

        let encoded = encode_frame(&message).unwrap();

        // Raw CBOR byte string overhead is a few dozen bytes; an integer array would exceed 2 KB.
        assert!(encoded.len() < payload.len() + 64);

        assert_eq!(
            decode_frame::<LiveClientMessage>(&encoded).unwrap(),
            message,
        );
    }

    #[test]
    fn ignores_unknown_additive_fields_for_forward_compatibility() {
        #[derive(Serialize)]
        enum FutureLiveClientMessage {
            Presence {
                #[serde(with = "serde_bytes")]
                payload: Vec<u8>,
                future_flag: bool,
            },
        }

        let future = FutureLiveClientMessage::Presence {
            payload: vec![1, 2, 3],
            future_flag: true,
        };

        let encoded = encode_frame(&future).unwrap();

        assert_eq!(
            decode_frame::<LiveClientMessage>(&encoded).unwrap(),
            LiveClientMessage::Presence {
                payload: vec![1, 2, 3],
            },
        );
    }
}
