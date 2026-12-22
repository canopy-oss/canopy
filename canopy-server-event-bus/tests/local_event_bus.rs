mod common;

use std::time::Duration;

use canopy_server_event_bus::{InMemoryEventBusConfig, LocalEventBus};
use tokio::time::timeout;

macro_rules! contract_tests {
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

contract_tests!(
    delivers_events_to_matching_tenant_and_source,
    fans_out_events_to_multiple_subscribers,
    isolates_tenants_and_sources,
    publishing_without_subscribers_succeeds,
    dropping_one_subscriber_does_not_affect_other_subscribers,
    preserves_access_policies_and_payloads,
    resubscribing_after_dropping_last_subscriber_delivers_events,
);

#[tokio::test]
async fn lagging_subscriber_reports_transport_failure() {
    let bus = LocalEventBus::new(InMemoryEventBusConfig {
        channel_capacity: 2,
    });

    timeout(
        Duration::from_secs(5),
        common::lagging_subscriber_reports_transport_failure(&bus),
    )
    .await
    .expect("lagging_subscriber_reports_transport_failure timed out");
}
