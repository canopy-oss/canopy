mod common;

use std::{num::NonZeroUsize, time::Duration};

use canopy_server_event_bus::{InMemoryEventBusConfig, LocalEventBus, LocalLiveObjectBus};
use tokio::time::timeout;

macro_rules! event_contract_tests {
    ($($case:ident),+ $(,)?) => { $(
        #[tokio::test]
        async fn $case() {
            let bus = LocalEventBus::default();

            timeout(Duration::from_secs(5), common::$case(&bus))
                .await
                .expect("event bus contract test timed out");
        }
    )+ };
}

macro_rules! live_contract_tests {
    ($($case:ident),+ $(,)?) => { $(
        #[tokio::test]
        async fn $case() {
            let bus = LocalLiveObjectBus::default();

            timeout(Duration::from_secs(5), common::$case(&bus))
                .await
                .expect("live object bus contract test timed out");
        }
    )+ };
}

event_contract_tests!(
    delivers_events_to_matching_tenant_and_source,
    fans_out_events_to_multiple_subscribers,
    isolates_tenants_and_sources,
    publishing_without_subscribers_succeeds,
    dropping_one_subscriber_does_not_affect_other_subscribers,
    preserves_access_policies_and_payloads,
    resubscribing_after_dropping_last_subscriber_delivers_events,
);

live_contract_tests!(
    live_delivers_all_message_variants_and_binary_payloads,
    live_fans_out_and_dropping_one_subscriber_preserves_others,
    live_isolates_tenants_objects_and_channel_kinds,
    live_publishing_without_subscribers_succeeds,
    live_resubscribing_after_dropping_last_subscriber_delivers_messages,
);

#[tokio::test]
async fn lagging_subscriber_reports_transport_failure() {
    let bus = LocalEventBus::new(InMemoryEventBusConfig {
        channel_capacity: NonZeroUsize::new(2).unwrap(),
    });

    timeout(
        Duration::from_secs(5),
        common::lagging_subscriber_reports_transport_failure(&bus),
    )
    .await
    .expect("lagging_subscriber_reports_transport_failure timed out");
}

#[tokio::test]
async fn live_presence_skips_lag_while_ops_and_control_report_transport_failure() {
    let bus = LocalLiveObjectBus::new(InMemoryEventBusConfig {
        channel_capacity: NonZeroUsize::new(2).unwrap(),
    });

    timeout(
        Duration::from_secs(5),
        common::live_presence_skips_lag_while_ops_and_control_report_transport_failure(&bus),
    )
    .await
    .expect("live_presence_skips_lag_while_ops_and_control_report_transport_failure timed out");
}
