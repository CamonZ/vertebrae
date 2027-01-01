//! Ordered `(epoch, seq)` per-conversation event stream and snapshot-subscribe cursor.
//!
//! Guarantees:
//! - Every emitted conversation delta carries a monotonic `(epoch, seq)`.
//! - Subscribers have bounded per-subscriber buffers; slow or stalled consumers
//!   never block or slow down provider streaming.
//! - Overflow, host epoch changes, or sequence gaps produce
//!   `StreamFrame::ResnapshotRequired` so clients resnapshot cleanly.

mod replay;

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::actor::ConversationSnapshot;
use crate::client::ChatRuntimeEvent;
use crate::stream_cursor_core::{
    reconcile_frame, CursorState, IncomingFrame, ReconcileOutcome, ResnapshotReasonCore,
};

/// Default bounded per-subscriber channel capacity.
pub const DEFAULT_SUBSCRIBER_BUFFER_CAPACITY: usize = 256;

/// Reason a subscriber must discard its local projection and request a fresh snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResnapshotReason {
    BufferOverflow,
    EpochChanged,
    CursorExpired,
}

impl From<ResnapshotReasonCore> for ResnapshotReason {
    fn from(value: ResnapshotReasonCore) -> Self {
        match value {
            ResnapshotReasonCore::BufferOverflow => Self::BufferOverflow,
            ResnapshotReasonCore::EpochChanged => Self::EpochChanged,
            ResnapshotReasonCore::CursorExpired => Self::CursorExpired,
        }
    }
}

/// Tagged union frame for the ordered `(epoch, seq)` stream protocol.
///
/// Serialized with `#[serde(tag = "kind", rename_all = "snake_case")]` and mirrored
/// in TypeScript as a discriminated union (`crates/gui/src/chat/streamFrame.ts`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StreamFrame<S = ConversationSnapshot, E = ChatRuntimeEvent> {
    Snapshot { epoch: u64, seq: u64, state: S },
    Delta { epoch: u64, seq: u64, event: E },
    ResnapshotRequired { reason: ResnapshotReason },
}

/// Monotonic `(epoch, seq)` cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct StreamCursor {
    pub epoch: u64,
    pub seq: u64,
}

struct SubscriberEntry<E> {
    id: u64,
    tx: mpsc::Sender<StreamFrame<ConversationSnapshot, E>>,
    overflowed: Arc<AtomicBool>,
}

struct ConversationStreamState<E> {
    seq: u64,
    subscribers: Vec<SubscriberEntry<E>>,
}

impl<E> Default for ConversationStreamState<E> {
    fn default() -> Self {
        Self {
            seq: 0,
            subscribers: Vec::new(),
        }
    }
}

/// Bounded per-subscriber receiver that surfaces buffer overflow as
/// `StreamFrame::ResnapshotRequired { reason: ResnapshotReason::BufferOverflow }`
/// without ever blocking the publisher.
pub struct StreamSubscription<E = ChatRuntimeEvent> {
    rx: mpsc::Receiver<StreamFrame<ConversationSnapshot, E>>,
    overflowed: Arc<AtomicBool>,
    on_drop: Option<Box<dyn FnOnce() + Send>>,
}

impl<E> Drop for StreamSubscription<E> {
    fn drop(&mut self) {
        if let Some(on_drop) = self.on_drop.take() {
            on_drop();
        }
    }
}

impl<E> StreamSubscription<E> {
    #[allow(dead_code)]
    pub(crate) fn from_parts(
        rx: mpsc::Receiver<StreamFrame<ConversationSnapshot, E>>,
        overflowed: Arc<AtomicBool>,
    ) -> Self {
        Self {
            rx,
            overflowed,
            on_drop: None,
        }
    }

    /// Create an immediately-closed subscription (e.g. when a UDS client is disconnected).
    pub fn closed() -> Self {
        let (_tx, rx) = mpsc::channel(1);
        Self {
            rx,
            overflowed: Arc::new(AtomicBool::new(false)),
            on_drop: None,
        }
    }

    #[cfg(unix)]
    pub(crate) fn from_parts_with_drop(
        rx: mpsc::Receiver<StreamFrame<ConversationSnapshot, E>>,
        overflowed: Arc<AtomicBool>,
        on_drop: Box<dyn FnOnce() + Send>,
    ) -> Self {
        Self {
            rx,
            overflowed,
            on_drop: Some(on_drop),
        }
    }

    /// Receive the next frame. If the subscriber's bounded buffer overflowed while
    /// it was stalled, stale buffered frames are drained and
    /// `ResnapshotRequired { reason: BufferOverflow }` is returned immediately.
    pub async fn recv(&mut self) -> Option<StreamFrame<ConversationSnapshot, E>> {
        if self.overflowed.swap(false, Ordering::AcqRel) {
            while self.rx.try_recv().is_ok() {}
            return Some(StreamFrame::ResnapshotRequired {
                reason: ResnapshotReason::BufferOverflow,
            });
        }
        let frame = self.rx.recv().await;
        if self.overflowed.swap(false, Ordering::AcqRel) {
            while self.rx.try_recv().is_ok() {}
            return Some(StreamFrame::ResnapshotRequired {
                reason: ResnapshotReason::BufferOverflow,
            });
        }
        frame
    }

    /// Non-blocking poll for tests and synchronous drains.
    pub fn try_recv(
        &mut self,
    ) -> Result<StreamFrame<ConversationSnapshot, E>, mpsc::error::TryRecvError> {
        if self.overflowed.swap(false, Ordering::AcqRel) {
            while self.rx.try_recv().is_ok() {}
            return Ok(StreamFrame::ResnapshotRequired {
                reason: ResnapshotReason::BufferOverflow,
            });
        }
        self.rx.try_recv()
    }
}

struct HubInner<E> {
    epoch: u64,
    streams: HashMap<String, ConversationStreamState<E>>,
    replay: replay::ReplayLog,
}

/// Hub owning host `epoch`, per-conversation monotonic `seq`, and bounded
/// per-subscriber channels.
pub struct ConversationStreamHub<E = ChatRuntimeEvent> {
    next_subscriber_id: AtomicU64,
    encode: fn(&E) -> Option<Vec<u8>>,
    inner: Mutex<HubInner<E>>,
}

impl<E> Default for ConversationStreamHub<E> {
    fn default() -> Self {
        Self::new(1)
    }
}

impl<E> ConversationStreamHub<E> {
    /// Create a new hub starting at `initial_epoch` (clamped to >= 1).
    pub fn new(initial_epoch: u64) -> Self {
        Self {
            next_subscriber_id: AtomicU64::new(1),
            encode: |_| None,
            inner: Mutex::new(HubInner {
                epoch: initial_epoch.max(1),
                streams: HashMap::new(),
                replay: replay::ReplayLog::default(),
            }),
        }
    }

    fn lock_inner(&self) -> std::sync::MutexGuard<'_, HubInner<E>> {
        match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// Current host epoch.
    pub fn epoch(&self) -> u64 {
        self.lock_inner().epoch
    }

    /// Increment host epoch (e.g. after daemon restart or state reset).
    /// Atomically updates `epoch` and resets all per-conversation `seq` counters.
    pub fn bump_epoch(&self) -> u64 {
        let mut inner = self.lock_inner();
        inner.epoch = inner.epoch.saturating_add(1);
        for state in inner.streams.values_mut() {
            state.seq = 0;
        }
        inner.replay = replay::ReplayLog::default();
        inner.epoch
    }

    /// Current `(epoch, seq)` cursor for a conversation.
    pub fn cursor(&self, conversation_id: &str) -> StreamCursor {
        let inner = self.lock_inner();
        let seq = inner
            .streams
            .get(conversation_id)
            .map_or(0, |state| state.seq);
        StreamCursor {
            epoch: inner.epoch,
            seq,
        }
    }

    pub(crate) fn forget(&self, id: &str) {
        let mut inner = self.lock_inner();
        inner.streams.remove(id);
        inner.replay.forget(id);
    }

    /// Build a `StreamFrame::Snapshot` stamped with the conversation's current `(epoch, seq)`.
    pub fn snapshot_frame(
        &self,
        conversation_id: &str,
        state: ConversationSnapshot,
    ) -> StreamFrame<ConversationSnapshot, E> {
        let cursor = self.cursor(conversation_id);
        StreamFrame::Snapshot {
            epoch: cursor.epoch,
            seq: cursor.seq,
            state,
        }
    }

    /// Subscribe to a conversation's ordered delta stream with a bounded buffer.
    pub fn subscribe(&self, conversation_id: &str, capacity: usize) -> StreamSubscription<E> {
        let bounded_capacity = capacity.max(1);
        let (tx, rx) = mpsc::channel(bounded_capacity);
        let overflowed = Arc::new(AtomicBool::new(false));
        let id = self.next_subscriber_id.fetch_add(1, Ordering::Relaxed);

        let mut inner = self.lock_inner();
        inner
            .streams
            .entry(conversation_id.to_owned())
            .or_default()
            .subscribers
            .push(SubscriberEntry {
                id,
                tx,
                overflowed: Arc::clone(&overflowed),
            });

        StreamSubscription {
            rx,
            overflowed,
            on_drop: None,
        }
    }

    /// Publish an event to all subscribers of `conversation_id` with the next
    /// monotonic `(epoch, seq)`. Never blocks on slow subscribers.
    pub fn publish(&self, conversation_id: &str, event: E) -> StreamCursor
    where
        E: Clone,
    {
        let record = (self.encode)(&event);
        let mut inner = self.lock_inner();
        let epoch = inner.epoch;
        let state = inner.streams.entry(conversation_id.to_owned()).or_default();
        state.seq = state.seq.saturating_add(1);
        let seq = state.seq;

        let mut closed_ids = Vec::new();
        for sub in &state.subscribers {
            let frame = StreamFrame::Delta {
                epoch,
                seq,
                event: event.clone(),
            };
            match sub.tx.try_send(frame) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(_)) => {
                    sub.overflowed.store(true, Ordering::Release);
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    closed_ids.push(sub.id);
                }
            }
        }

        if !closed_ids.is_empty() {
            state
                .subscribers
                .retain(|sub| !closed_ids.contains(&sub.id));
        }

        if let Some(data) = record {
            if let Err(error) = inner.replay.append(conversation_id, seq, &data) {
                log::error!("Failed to retain daemon event: {error}");
            }
        }
        StreamCursor { epoch, seq }
    }
}

impl ConversationStreamHub<ChatRuntimeEvent> {
    /// Every publisher on the daemon hub records the same sequence, including
    /// events that never reach a particular subscriber.
    pub(crate) fn recording(epoch: u64) -> Self {
        Self {
            encode: |event| match event {
                ChatRuntimeEvent::LocalChat(chat) => serde_json::to_vec(chat)
                    .map_err(|error| log::error!("Failed to encode chat event: {error}"))
                    .ok(),
                // Never replay permission contents. Keep only a sequence marker.
                ChatRuntimeEvent::PermissionRequest(_)
                | ChatRuntimeEvent::PermissionDismissed(_) => Some(Vec::new()),
            },
            ..Self::new(epoch)
        }
    }

    pub(crate) fn replay(
        &self,
        id: &str,
        after: StreamCursor,
    ) -> Result<
        (StreamCursor, Vec<Option<crate::events::LocalChatEvent>>),
        crate::LocalChatSessionError,
    > {
        let failure =
            || crate::LocalChatSessionError::StartFailed("Chat replay unavailable".into());
        let (cursor, records) = {
            let inner = self.lock_inner();
            let start = if after.epoch == inner.epoch {
                after
            } else {
                StreamCursor {
                    epoch: inner.epoch,
                    seq: 0,
                }
            };
            inner.replay.page(id, start).map_err(|_| failure())?
        };
        let events = records
            .into_iter()
            .map(|data| {
                if data.is_empty() {
                    Ok(None)
                } else {
                    serde_json::from_slice(&data)
                        .map(Some)
                        .map_err(|_| failure())
                }
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok((cursor, events))
    }
}

/// Client-side reconciler that buffers live deltas during snapshot transfer,
/// deduplicates deltas already included in the snapshot, and surfaces
/// `ResnapshotRequired` on overflow, epoch mismatch, or sequence gaps.
pub struct ClientStreamReconciler<S, E> {
    cursor: CursorState,
    pending_deltas: VecDeque<(u64, u64, E)>,
    state: Option<S>,
}

/// Action returned by [`ClientStreamReconciler::handle_frame`].
#[derive(Debug, PartialEq, Eq)]
pub enum ReconcilerAction<E> {
    /// Snapshot was installed and any contiguous buffered deltas were drained.
    SnapshotApplied {
        epoch: u64,
        seq: u64,
        drained_deltas: Vec<E>,
    },
    /// In-order delta was applied immediately.
    DeltaApplied { epoch: u64, seq: u64, event: E },
    /// Delta was buffered while waiting for the initial snapshot.
    Buffered,
    /// Delta was a duplicate already covered by the current cursor.
    DuplicateDropped,
    /// Continuity was broken; caller must fetch a fresh snapshot.
    ResnapshotRequired(ResnapshotReason),
}

impl<S, E> Default for ClientStreamReconciler<S, E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S, E> ClientStreamReconciler<S, E> {
    pub fn new() -> Self {
        Self {
            cursor: CursorState::new(),
            pending_deltas: VecDeque::new(),
            state: None,
        }
    }

    pub fn cursor(&self) -> CursorState {
        self.cursor
    }

    pub fn state(&self) -> Option<&S> {
        self.state.as_ref()
    }

    /// Reset the reconciler to await a fresh snapshot.
    pub fn reset_for_resnapshot(&mut self) {
        self.cursor = CursorState::new();
        self.pending_deltas.clear();
    }

    /// Reconcile an incoming [`StreamFrame`].
    pub fn handle_frame(&mut self, frame: StreamFrame<S, E>) -> ReconcilerAction<E> {
        match frame {
            StreamFrame::ResnapshotRequired { reason } => {
                self.reset_for_resnapshot();
                ReconcilerAction::ResnapshotRequired(reason)
            }
            StreamFrame::Snapshot { epoch, seq, state } => {
                let outcome = reconcile_frame(self.cursor, IncomingFrame::Snapshot { epoch, seq });
                if let ReconcileOutcome::Applied { next } = outcome {
                    self.cursor = next;
                    self.state = Some(state);
                }

                let mut drained = Vec::new();
                while let Some((d_epoch, d_seq, event)) = self.pending_deltas.pop_front() {
                    match reconcile_frame(
                        self.cursor,
                        IncomingFrame::Delta {
                            epoch: d_epoch,
                            seq: d_seq,
                        },
                    ) {
                        ReconcileOutcome::Applied { next } => {
                            self.cursor = next;
                            drained.push(event);
                        }
                        ReconcileOutcome::Duplicate { .. } => {}
                        ReconcileOutcome::Resnapshot { reason } => {
                            self.reset_for_resnapshot();
                            return ReconcilerAction::ResnapshotRequired(reason.into());
                        }
                        ReconcileOutcome::Buffered { .. } => {}
                    }
                }

                ReconcilerAction::SnapshotApplied {
                    epoch: self.cursor.epoch,
                    seq: self.cursor.seq,
                    drained_deltas: drained,
                }
            }
            StreamFrame::Delta { epoch, seq, event } => {
                match reconcile_frame(self.cursor, IncomingFrame::Delta { epoch, seq }) {
                    ReconcileOutcome::Buffered { .. } => {
                        self.pending_deltas.push_back((epoch, seq, event));
                        ReconcilerAction::Buffered
                    }
                    ReconcileOutcome::Duplicate { .. } => ReconcilerAction::DuplicateDropped,
                    ReconcileOutcome::Applied { next } => {
                        self.cursor = next;
                        ReconcilerAction::DeltaApplied { epoch, seq, event }
                    }
                    ReconcileOutcome::Resnapshot { reason } => {
                        self.reset_for_resnapshot();
                        ReconcilerAction::ResnapshotRequired(reason.into())
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn snapshot_subscribe_buffers_and_deduplicates_deltas() {
        let mut reconciler: ClientStreamReconciler<String, String> = ClientStreamReconciler::new();

        // Live deltas arrive while snapshot is in flight (seqs 2, 3, 4).
        assert_eq!(
            reconciler.handle_frame(StreamFrame::Delta {
                epoch: 1,
                seq: 2,
                event: "e2".into(),
            }),
            ReconcilerAction::Buffered
        );
        assert_eq!(
            reconciler.handle_frame(StreamFrame::Delta {
                epoch: 1,
                seq: 3,
                event: "e3".into(),
            }),
            ReconcilerAction::Buffered
        );
        assert_eq!(
            reconciler.handle_frame(StreamFrame::Delta {
                epoch: 1,
                seq: 4,
                event: "e4".into(),
            }),
            ReconcilerAction::Buffered
        );

        // Snapshot arrives at (epoch=1, seq=2): e2 is deduplicated, e3 and e4 are drained in order.
        assert_eq!(
            reconciler.handle_frame(StreamFrame::Snapshot {
                epoch: 1,
                seq: 2,
                state: "snap@2".into(),
            }),
            ReconcilerAction::SnapshotApplied {
                epoch: 1,
                seq: 4,
                drained_deltas: vec!["e3".into(), "e4".into()],
            }
        );

        // Next in-order delta (seq=5) applies cleanly.
        assert_eq!(
            reconciler.handle_frame(StreamFrame::Delta {
                epoch: 1,
                seq: 5,
                event: "e5".into(),
            }),
            ReconcilerAction::DeltaApplied {
                epoch: 1,
                seq: 5,
                event: "e5".into(),
            }
        );
    }

    #[test]
    fn epoch_change_and_gap_trigger_resnapshot() {
        let mut reconciler: ClientStreamReconciler<String, String> = ClientStreamReconciler::new();
        reconciler.handle_frame(StreamFrame::Snapshot {
            epoch: 1,
            seq: 5,
            state: "snap@5".into(),
        });

        // Sequence gap (7 instead of 6) -> CursorExpired.
        assert_eq!(
            reconciler.handle_frame(StreamFrame::Delta {
                epoch: 1,
                seq: 7,
                event: "e7".into(),
            }),
            ReconcilerAction::ResnapshotRequired(ResnapshotReason::CursorExpired)
        );

        // Re-snapshot at epoch 1, seq 7.
        reconciler.handle_frame(StreamFrame::Snapshot {
            epoch: 1,
            seq: 7,
            state: "snap@7".into(),
        });

        // Host epoch bump (epoch=2) -> EpochChanged.
        assert_eq!(
            reconciler.handle_frame(StreamFrame::Delta {
                epoch: 2,
                seq: 1,
                event: "e1".into(),
            }),
            ReconcilerAction::ResnapshotRequired(ResnapshotReason::EpochChanged)
        );
    }

    /// Testing Criterion 3: Forced slow-consumer test proves a stalled client
    /// triggers resnapshot recovery without blocking or slowing provider streaming.
    #[tokio::test]
    async fn slow_consumer_triggers_resnapshot_without_blocking_publisher() {
        let hub = Arc::new(ConversationStreamHub::<u64>::new(1));

        // Stalled client with a tiny buffer of 4 frames.
        let mut slow_sub = hub.subscribe("conv-1", 4);
        // Fast client with a generous buffer.
        let mut fast_sub = hub.subscribe("conv-1", 2048);

        let total_events = 1000_u64;
        let (published, all_published) = std::sync::mpsc::channel();
        let publisher = Arc::clone(&hub);
        std::thread::spawn(move || {
            let cursors: Vec<_> = (1..=total_events)
                .map(|event| publisher.publish("conv-1", event))
                .collect();
            published.send(cursors).unwrap();
        });
        // Nobody reads until this returns, so a publisher that waits for a
        // subscriber never gets here.
        let cursors = all_published
            .recv_timeout(Duration::from_secs(20))
            .expect("publishing must not wait for the stalled subscriber");
        let expected = (1..=total_events).map(|seq| StreamCursor { epoch: 1, seq });
        assert!(cursors.into_iter().eq(expected));

        // Fast subscriber received all 1000 events in exact order.
        for expected in 1..=total_events {
            match fast_sub.recv().await {
                Some(StreamFrame::Delta { epoch, seq, event }) => {
                    assert_eq!(epoch, 1);
                    assert_eq!(seq, expected);
                    assert_eq!(event, expected);
                }
                other => panic!("fast subscriber expected Delta({expected}), got {other:?}"),
            }
        }

        // Slow subscriber immediately observes ResnapshotRequired(BufferOverflow).
        match slow_sub.recv().await {
            Some(StreamFrame::ResnapshotRequired { reason }) => {
                assert_eq!(reason, ResnapshotReason::BufferOverflow);
            }
            other => panic!("slow subscriber expected BufferOverflow, got {other:?}"),
        }

        // After resnapshot, slow subscriber receives subsequent live deltas cleanly.
        let cursor = hub.publish("conv-1", 1001);
        assert_eq!(
            cursor,
            StreamCursor {
                epoch: 1,
                seq: 1001
            }
        );
        match slow_sub.recv().await {
            Some(StreamFrame::Delta { epoch, seq, event }) => {
                assert_eq!(epoch, 1);
                assert_eq!(seq, 1001);
                assert_eq!(event, 1001);
            }
            other => panic!("slow subscriber expected recovered Delta(1001), got {other:?}"),
        }
    }

    #[test]
    fn concurrent_bump_epoch_and_publish_is_atomic() {
        use std::collections::HashSet;
        use std::thread;

        let hub = Arc::new(ConversationStreamHub::<u64>::new(1));
        let mut sub = hub.subscribe("conv-1", 4096);

        let pub_hub = Arc::clone(&hub);
        let pub_thread = thread::spawn(move || {
            let mut cursors = Vec::with_capacity(500);
            for i in 0..500_u64 {
                cursors.push(pub_hub.publish("conv-1", i));
            }
            cursors
        });

        let bump_hub = Arc::clone(&hub);
        let bump_thread = thread::spawn(move || {
            for _ in 0..50 {
                bump_hub.bump_epoch();
                thread::yield_now();
            }
        });

        let cursors = pub_thread.join().expect("pub thread");
        bump_thread.join().expect("bump thread");

        // Every published (epoch, seq) must be strictly increasing in lexicographical order
        // and never produce duplicate (epoch, seq) pairs.
        let mut seen = HashSet::new();
        let mut prev = (0_u64, 0_u64);
        for c in &cursors {
            let pair = (c.epoch, c.seq);
            assert!(
                seen.insert(pair),
                "duplicate (epoch, seq) emitted: {pair:?}"
            );
            assert!(
                pair > prev,
                "non-monotonic (epoch, seq): prev={prev:?}, next={pair:?}"
            );
            prev = pair;
        }

        // Subscriber frames must also be strictly increasing in (epoch, seq).
        let mut sub_prev = (0_u64, 0_u64);
        let mut count = 0;
        while let Ok(StreamFrame::Delta { epoch, seq, .. }) = sub.try_recv() {
            let pair = (epoch, seq);
            assert!(
                pair > sub_prev,
                "subscriber observed non-monotonic (epoch, seq): prev={sub_prev:?}, next={pair:?}"
            );
            sub_prev = pair;
            count += 1;
        }
        assert_eq!(count, 500);
    }

    #[test]
    fn delta_published_during_snapshot_is_applied_not_dropped() {
        let hub: ConversationStreamHub<String> = ConversationStreamHub::new(1);
        let mut sub = hub.subscribe("conv-1", 16);
        let mut reconciler: ClientStreamReconciler<String, String> = ClientStreamReconciler::new();

        // Capture cursor BEFORE snapshot read completes.
        let snap_cursor = hub.cursor("conv-1");

        // A concurrent delta is published while snapshot transfer is in flight.
        let delta_cursor = hub.publish("conv-1", "concurrent-delta".into());
        assert_eq!(delta_cursor.epoch, snap_cursor.epoch);
        assert_eq!(delta_cursor.seq, snap_cursor.seq + 1);

        // Client buffers the live delta before the snapshot arrives.
        let frame = sub.try_recv().expect("delta frame");
        assert_eq!(
            reconciler.handle_frame(match frame {
                StreamFrame::Delta { epoch, seq, event } => {
                    StreamFrame::Delta { epoch, seq, event }
                }
                other => panic!("expected Delta, got {other:?}"),
            }),
            ReconcilerAction::Buffered
        );

        // Snapshot arrives stamped with the pre-read cursor: concurrent delta MUST be applied, not dropped.
        let action = reconciler.handle_frame(StreamFrame::Snapshot {
            epoch: snap_cursor.epoch,
            seq: snap_cursor.seq,
            state: "snap@0".into(),
        });
        assert_eq!(
            action,
            ReconcilerAction::SnapshotApplied {
                epoch: 1,
                seq: 1,
                drained_deltas: vec!["concurrent-delta".into()],
            }
        );
    }
}
