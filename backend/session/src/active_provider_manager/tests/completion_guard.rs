use super::{create_test_app_config_single_provider_pool, ActiveProviderManager, ConnectionKind};
use crate::{EventManager, ManagedProviderHandle};
use futures::FutureExt;
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::time::{advance, timeout, Instant};
use tokio_util::sync::CancellationToken;
use tuliprox_core::model::{ProviderHandle, SharedSubscriberId};

const PAST_PREEMPTION_CEILING: Duration = Duration::from_secs(2);

#[tokio::test(start_paused = true)]
async fn immediate_exact_and_lineup_preemption_publish_a_slot_that_shutdown_can_drain() {
    for exact in [true, false] {
        let slot = OneSlot::new();
        let _victim = slot.victim(); // No owner: preemption takes the immediate Acquired path.
        let viewer = if exact { slot.exact_viewer(None).now_or_never() } else { slot.lineup_viewer().now_or_never() }
            .expect("preemption should not suspend without a body owner")
            .expect("preemption should yield a replacement slot");
        assert_eq!(slot.manager.get_provider_connections_count(), 1);
        slot.manager.shutdown();
        assert!(viewer.cancel_token.as_ref().unwrap().is_cancelled());
        assert_eq!(slot.manager.get_provider_connections_count(), 0);
        assert!(slot.manager.read_connections().single.is_empty());
    }
}

struct OneSlot {
    manager: Arc<ActiveProviderManager>,
    provider: Arc<str>,
    victim_addr: SocketAddr,
    viewer_addr: SocketAddr,
}

impl OneSlot {
    fn new() -> Self {
        Self {
            manager: Arc::new(ActiveProviderManager::new(
                &create_test_app_config_single_provider_pool(),
                &Arc::new(EventManager::new()),
            )),
            provider: Arc::from("provider_1"),
            victim_addr: ([127, 0, 0, 1], 49_900).into(),
            viewer_addr: ([127, 0, 0, 1], 49_901).into(),
        }
    }

    fn victim(&self) -> ManagedProviderHandle { self.victim_with_owner(None) }

    fn victim_with_owner(&self, owner: Option<&str>) -> ManagedProviderHandle {
        let handle = self
            .manager
            .acquire_exact_connection_with_grace_for_session(
                &self.provider,
                &self.victim_addr,
                false,
                10,
                ConnectionKind::Normal,
                owner,
            )
            .expect("one free slot");
        ManagedProviderHandle::new(Arc::clone(&self.manager), handle)
    }

    fn try_viewer(&self) -> Option<ProviderHandle> {
        self.manager.try_acquire_exact_connection_with_lease_for_session(
            &self.provider,
            &self.viewer_addr,
            0,
            ConnectionKind::Normal,
            None,
        )
    }

    async fn exact_viewer(&self, deadline: Option<Instant>) -> Option<ProviderHandle> {
        self.manager
            .acquire_exact_connection_with_lease_for_session_until(
                &self.provider,
                &self.viewer_addr,
                false,
                0,
                ConnectionKind::Normal,
                None,
                deadline,
            )
            .await
    }

    async fn lineup_viewer(&self) -> Option<ProviderHandle> {
        self.manager
            .acquire_connection_with_lease_for_session_await(
                &self.provider,
                &self.viewer_addr,
                false,
                0,
                ConnectionKind::Normal,
                None,
            )
            .await
    }

    fn assert_slot_held(&self) {
        assert_eq!(self.manager.get_provider_connections_count(), 1, "draining owner must still occupy the slot");
        assert!(self.try_viewer().is_none(), "the occupied slot must not be reusable");
    }

    async fn finish_and_verify_wakeup(&self, completion: &CancellationToken, victim: Option<ManagedProviderHandle>) {
        let notify = self.manager.provider_capacity_notify(&self.provider);
        let notified = notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        completion.cancel();
        timeout(Duration::from_millis(100), notified).await.expect("completion must wake capacity waiters");
        assert_eq!(self.manager.get_provider_connections_count(), 0);
        let successor = self.try_viewer().expect("completion must make capacity reusable");
        let duplicate = notify.notified();
        tokio::pin!(duplicate);
        duplicate.as_mut().enable();
        drop(victim);
        tokio::task::yield_now().await;
        assert!(duplicate.as_mut().now_or_never().is_none(), "no duplicate release notification");
        self.assert_slot_held(); // A duplicate decrement would expose the successor's slot.
        self.manager.release_handle(&successor);
    }
}

fn tokens(victim: &ManagedProviderHandle) -> (CancellationToken, CancellationToken) {
    let handle = victim.handle().unwrap();
    (handle.cancel_token.clone().unwrap(), handle.completion_token.clone().unwrap())
}

#[tokio::test(start_paused = true)]
async fn guarded_exact_preemption_times_out_without_reusing_the_slot() {
    let slot = OneSlot::new();
    let victim = slot.victim();
    assert!(victim.register_completion_guarded_body_owner());
    let (stop, completion) = tokens(&victim);
    let mut viewer = Box::pin(slot.exact_viewer(None));
    assert!(futures::poll!(&mut viewer).is_pending());
    assert!(stop.is_cancelled());
    advance(PAST_PREEMPTION_CEILING).await;
    assert!(
        viewer.now_or_never().expect("caller must not extend its wait").is_none(),
        "exact timeout freed the victim"
    );
    assert!(!completion.is_cancelled());
    slot.manager.reconcile_connections();
    slot.assert_slot_held();
    slot.finish_and_verify_wakeup(&completion, Some(victim)).await;
}

#[tokio::test(start_paused = true)]
async fn guarded_lineup_preemption_times_out_without_reusing_the_slot() {
    let slot = OneSlot::new();
    let victim = slot.victim();
    assert!(victim.register_completion_guarded_body_owner());
    let (stop, completion) = tokens(&victim);
    let mut viewer = Box::pin(slot.lineup_viewer());
    assert!(futures::poll!(&mut viewer).is_pending());
    assert!(stop.is_cancelled());
    advance(PAST_PREEMPTION_CEILING).await;
    assert!(
        viewer.now_or_never().expect("caller must not extend its wait").is_none(),
        "lineup timeout freed the victim"
    );
    slot.assert_slot_held();
    slot.finish_and_verify_wakeup(&completion, Some(victim)).await;
}

#[tokio::test(start_paused = true)]
async fn guarded_reaper_survives_dropped_preempting_request() {
    let slot = OneSlot::new();
    let victim = slot.victim();
    assert!(victim.register_completion_guarded_body_owner());
    let (stop, completion) = tokens(&victim);
    let mut viewer = Box::pin(slot.exact_viewer(None));
    assert!(futures::poll!(&mut viewer).is_pending());
    assert!(stop.is_cancelled());
    drop(viewer);
    tokio::task::yield_now().await; // Start the detached reaper before advancing its clock.
    advance(PAST_PREEMPTION_CEILING).await;
    tokio::task::yield_now().await;
    slot.assert_slot_held();
    slot.finish_and_verify_wakeup(&completion, Some(victim)).await;
}

#[tokio::test(start_paused = true)]
async fn guarded_exact_preemption_keeps_the_shorter_caller_deadline() {
    let slot = OneSlot::new();
    let victim = slot.victim();
    assert!(victim.register_completion_guarded_body_owner());
    let (stop, completion) = tokens(&victim);
    let started = Instant::now();
    let deadline = started + Duration::from_millis(100);
    assert!(slot.exact_viewer(Some(deadline)).await.is_none());
    assert_eq!(Instant::now(), deadline, "a shorter caller deadline still applies");
    assert!(stop.is_cancelled());
    // The caller has returned, and only manager-owned cleanup can release now.
    advance(PAST_PREEMPTION_CEILING).await;
    tokio::task::yield_now().await;
    slot.assert_slot_held();
    slot.finish_and_verify_wakeup(&completion, Some(victim)).await;
}

#[tokio::test(start_paused = true)]
async fn guarded_owner_drop_requests_stop_and_waits_for_completion() {
    let slot = OneSlot::new();
    let victim = slot.victim();
    assert!(victim.register_completion_guarded_body_owner());
    let (stop, completion) = tokens(&victim);
    let id = victim.handle().unwrap().allocation_id;
    drop(victim);
    assert!(stop.is_cancelled());
    advance(PAST_PREEMPTION_CEILING).await;
    slot.manager.complete_release(id);
    slot.assert_slot_held();
    slot.finish_and_verify_wakeup(&completion, None).await;
}

#[tokio::test(start_paused = true)]
async fn guarded_registration_rejects_stale_generation() {
    let slot = OneSlot::new();
    let mut victim = slot.victim();
    let old = victim.handle().unwrap().clone();
    let stale = ManagedProviderHandle::new(Arc::clone(&slot.manager), old);
    let (stop, completion) = victim.renew_opening_tokens().expect("new generation");
    assert!(!stale.register_completion_guarded_body_owner());
    assert!(victim.register_completion_guarded_body_owner());
    drop(stale);
    assert!(!stop.is_cancelled(), "stale handle drop must not cancel the registered generation");
    slot.manager.release_connection(&slot.victim_addr);
    assert!(stop.is_cancelled());
    slot.finish_and_verify_wakeup(&completion, Some(victim)).await;
}

#[tokio::test(start_paused = true)]
async fn guarded_registration_rejects_already_owned_allocations() {
    let slot = OneSlot::new();
    let legacy = slot.victim();
    assert!(legacy.register_body_owner());
    assert!(!legacy.register_completion_guarded_body_owner());
    let (_, completion) = tokens(&legacy);
    completion.cancel();
    drop(legacy);
    let guarded = slot.victim();
    assert!(guarded.register_completion_guarded_body_owner());
    assert!(!guarded.register_completion_guarded_body_owner());
    assert!(!guarded.register_body_owner());
}

#[tokio::test(start_paused = true)]
async fn guarded_registration_rejects_completed_closing_and_missing_allocations() {
    let slot = OneSlot::new();
    let completed = slot.victim();
    tokens(&completed).1.cancel();
    assert!(!completed.register_completion_guarded_body_owner());
    drop(completed);
    let closing = slot.victim();
    let id = closing.handle().unwrap().allocation_id;
    slot.manager.mark_closing(id);
    assert!(!closing.register_completion_guarded_body_owner());
    slot.manager.complete_release(id);
    assert!(!closing.register_completion_guarded_body_owner());
}

#[tokio::test(start_paused = true)]
async fn guarded_owner_cannot_be_reopened() {
    let slot = OneSlot::new();
    let mut victim = slot.victim();
    assert!(victim.register_completion_guarded_body_owner());
    assert!(victim.renew_opening_tokens().is_none(), "renewal cannot replace the registered completion token");
}

#[tokio::test(start_paused = true)]
async fn guarded_owner_cannot_be_promoted_to_shared() {
    let slot = OneSlot::new();
    let victim = slot.victim();
    assert!(victim.register_completion_guarded_body_owner());
    assert!(!slot.manager.make_shared_connection(
        victim.handle().unwrap(),
        "shared",
        SharedSubscriberId::from_stream_uid(1),
    ));
}

#[tokio::test(start_paused = true)]
async fn guarded_reaper_survives_cancelled_supersede_wait() {
    let slot = OneSlot::new();
    let victim = slot.victim_with_owner(Some("guarded"));
    assert!(victim.register_completion_guarded_body_owner());
    let (stop, completion) = tokens(&victim);
    let addrs = [slot.victim_addr];
    let mut supersede = Box::pin(slot.manager.release_playback_connections_await("guarded", &addrs));
    assert!(futures::poll!(&mut supersede).is_pending());
    assert!(stop.is_cancelled());
    drop(supersede);
    slot.finish_and_verify_wakeup(&completion, Some(victim)).await;
}

#[tokio::test(start_paused = true)]
async fn guarded_reaper_exits_after_the_last_manager_is_dropped() {
    let runtime = tokio::runtime::Handle::current();
    let idle = runtime.metrics().num_alive_tasks();
    let slot = OneSlot::new();
    let before_registration = runtime.metrics().num_alive_tasks(); // Includes the fixture's meter sampler.
    let victim = slot.victim();
    assert!(victim.register_completion_guarded_body_owner());
    let (stop, completion) = tokens(&victim);
    drop(victim);
    tokio::task::yield_now().await;
    assert!(stop.is_cancelled());
    assert!(!completion.is_cancelled());
    assert_eq!(runtime.metrics().num_alive_tasks(), before_registration + 1, "the incomplete owner still has a reaper");
    assert_eq!(slot.manager.get_provider_connections_count(), 1);

    drop(slot); // No shutdown call and no completion signal; the runtime is still running.
    timeout(Duration::from_millis(100), async {
        while runtime.metrics().num_alive_tasks() > idle {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("a guarded reaper must exit when its manager is dropped");
    assert!(!completion.is_cancelled(), "teardown must not fabricate completion");
}

#[tokio::test(start_paused = true)]
async fn shutdown_does_not_readmit_into_the_discarded_guarded_slot() {
    let slot = OneSlot::new();
    let victim = slot.victim();
    assert!(victim.register_completion_guarded_body_owner());
    let (stop, completion) = tokens(&victim);
    slot.manager.shutdown();
    assert!(stop.is_cancelled());
    assert!(!completion.is_cancelled());
    assert!(slot
        .manager
        .acquire_exact_connection_with_lease_for_session(
            &slot.provider,
            &slot.viewer_addr,
            false,
            0,
            ConnectionKind::Normal,
            None,
        )
        .is_none());
}
