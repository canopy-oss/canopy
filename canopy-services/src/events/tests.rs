use std::{future, future::Future, pin::Pin};

use mockall::{Sequence, mock, predicate::eq};
use tokio::time::Instant;
use uuid::Uuid;

use super::*;

mock! {
    Transport {}

    impl Transport for Transport {
        type Message = EventMessage;
        type Error = ();

        fn send<'life0, 'async_trait>(
            &'life0 mut self,
            message: EventMessage,
        ) -> Pin<Box<dyn Future<Output = Result<(), ()>> + Send + 'async_trait>>
        where
            'life0: 'async_trait,
            Self: 'async_trait;

        fn recv<'life0, 'async_trait>(
            &'life0 mut self,
        ) -> Pin<Box<dyn Future<Output = Option<Result<EventMessage, ()>>> + Send + 'async_trait>>
        where
            'life0: 'async_trait,
            Self: 'async_trait;
    }
}

fn tenant_id() -> TenantId {
    TenantId::from(Uuid::from_u128(1))
}

fn user_id() -> UserId {
    UserId::from(Uuid::from_u128(2))
}

fn hello_message() -> EventMessage {
    EventMessage::Event(ServerEvent::Hello {
        tenant_id: tenant_id(),
        user_id: user_id(),
    })
}

#[tokio::test(start_paused = true)]
async fn greets_client_echoes_text_and_exits_on_close() {
    let mut transport = MockTransport::new();
    let mut sequence = Sequence::new();

    transport
        .expect_send()
        .with(eq(hello_message()))
        .times(1)
        .in_sequence(&mut sequence)
        .returning(|_| Box::pin(async { Ok(()) }));

    transport
        .expect_recv()
        .times(1)
        .in_sequence(&mut sequence)
        .returning(|| Box::pin(async { Some(Ok(EventMessage::Text("hello canopy".into()))) }));

    transport
        .expect_send()
        .with(eq(EventMessage::Text("hello canopy".into())))
        .times(1)
        .in_sequence(&mut sequence)
        .returning(|_| Box::pin(async { Ok(()) }));

    transport
        .expect_recv()
        .times(1)
        .in_sequence(&mut sequence)
        .returning(|| Box::pin(async { Some(Ok(EventMessage::Close)) }));

    EventService::new()
        .serve(tenant_id(), user_id(), transport)
        .await;
}

#[tokio::test(start_paused = true)]
async fn heartbeat_pings_keep_responsive_clients_alive_and_drop_silent_ones() {
    let mut transport = MockTransport::new();
    let mut sequence = Sequence::new();
    let start = Instant::now();

    transport
        .expect_send()
        .with(eq(hello_message()))
        .times(1)
        .in_sequence(&mut sequence)
        .returning(|_| Box::pin(async { Ok(()) }));

    transport
        .expect_recv()
        .times(1)
        .in_sequence(&mut sequence)
        .returning(|| Box::pin(future::pending()));

    transport
        .expect_send()
        .with(eq(EventMessage::Ping))
        .times(1)
        .in_sequence(&mut sequence)
        .returning(|_| Box::pin(async { Ok(()) }));

    transport
        .expect_recv()
        .times(1)
        .in_sequence(&mut sequence)
        .returning(|| Box::pin(async { Some(Ok(EventMessage::Pong)) }));

    transport
        .expect_recv()
        .times(1)
        .in_sequence(&mut sequence)
        .returning(|| Box::pin(future::pending()));

    transport
        .expect_send()
        .with(eq(EventMessage::Ping))
        .times(1)
        .in_sequence(&mut sequence)
        .returning(|_| Box::pin(async { Ok(()) }));

    transport
        .expect_recv()
        .times(1)
        .in_sequence(&mut sequence)
        .returning(|| Box::pin(future::pending()));

    EventService::new()
        .serve(tenant_id(), user_id(), transport)
        .await;

    assert_eq!(start.elapsed(), DEFAULT_PING_INTERVAL * 3);
}

#[tokio::test(start_paused = true)]
async fn stalled_send_times_out_and_closes_connection() {
    let mut transport = MockTransport::new();
    let start = Instant::now();

    transport
        .expect_send()
        .with(eq(hello_message()))
        .times(1)
        .returning(|_| Box::pin(future::pending()));

    EventService::new()
        .serve(tenant_id(), user_id(), transport)
        .await;

    assert_eq!(start.elapsed(), DEFAULT_SEND_TIMEOUT);
}

#[tokio::test(start_paused = true)]
async fn transport_error_ends_session() {
    let mut transport = MockTransport::new();
    let mut sequence = Sequence::new();

    transport
        .expect_send()
        .with(eq(hello_message()))
        .times(1)
        .in_sequence(&mut sequence)
        .returning(|_| Box::pin(async { Ok(()) }));

    transport
        .expect_recv()
        .times(1)
        .in_sequence(&mut sequence)
        .returning(|| Box::pin(async { Some(Err(())) }));

    EventService::new()
        .serve(tenant_id(), user_id(), transport)
        .await;
}
