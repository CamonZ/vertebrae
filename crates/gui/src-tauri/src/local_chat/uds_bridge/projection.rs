use std::collections::{HashMap, HashSet};

use tauri::Emitter;
use tokio::sync::broadcast::error::RecvError;
use vertebrae_chat_runtime::stream::StreamCursor;
use vertebrae_chat_runtime::{
    ChatRuntimeClient, ChatRuntimeEvent as Event, ChatRuntimeSnapshot as Snapshot,
    ChatRuntimeSnapshotQuery as Query, LocalChatEvent, LocalChatSessionError,
};

use super::{forward_event_to_tauri, DaemonChatRuntimeClient, StreamFrame, UdsChatRuntimeClient};

/// Survives transport replacement. Only this loop writes the desktop projection.
#[derive(Default)]
pub(super) struct Projection {
    cursors: HashMap<String, StreamCursor>,
    pending: HashMap<String, String>,
    owners: HashMap<String, String>,
}

struct Output<'a> {
    bridge: &'a DaemonChatRuntimeClient,
    app: Option<&'a tauri::AppHandle>,
    visible: Option<HashSet<String>>,
}

impl Output<'_> {
    fn retire(&self, backend: &str, request: &str) {
        if let Some(app) = self.app {
            if let Err(error) = app.emit("local-chat-request-retired", (backend, request)) {
                log::warn!("Failed to retire permission card: {error}");
            }
        }
    }

    fn emit(&self, event: Event) {
        if let Some(app) = self.app {
            forward_event_to_tauri(app, &event);
        }
        let _ = self.bridge.events_tx.send(event);
    }
}

impl Projection {
    pub(super) async fn follow(
        &mut self,
        client: &UdsChatRuntimeClient,
        bridge: &DaemonChatRuntimeClient,
        app: Option<&tauri::AppHandle>,
        changes: &mut tokio::sync::watch::Receiver<HashSet<String>>,
    ) -> Result<(), LocalChatSessionError> {
        let mut out = Output {
            bridge,
            app,
            visible: app.map(|_| changes.borrow_and_update().clone()),
        };
        // Subscribe first. Frames queued during recovery are checked against the
        // installed cursor before being routed to either desktop consumer.
        let mut rx = client.ordered_events();
        self.restore(client, &out).await?;
        loop {
            let next = tokio::select! {
                () = client.closed() => return Ok(()),
                Ok(()) = changes.changed(), if app.is_some() => {
                    out.visible = Some(changes.borrow_and_update().clone());
                    self.restore(client,&out).await?;
                    continue;
                }
                next = rx.recv() => next,
            };
            match next {
                Err(RecvError::Closed) => return Ok(()),
                Ok(None) | Err(RecvError::Lagged(_)) => self.restore(client, &out).await?,
                Ok(Some((Some(cursor), event))) => self.apply(client, &out, cursor, event).await?,
                Ok(Some((None, event))) => out.emit(event),
            }
        }
    }

    async fn apply(
        &mut self,
        client: &UdsChatRuntimeClient,
        out: &Output<'_>,
        cursor: StreamCursor,
        event: Event,
    ) -> Result<(), LocalChatSessionError> {
        let id = match &event {
            // Annotations are keyed by persistent chat ID, not backend session.
            // Their durable transcript is loaded separately on hydration.
            Event::LocalChat(LocalChatEvent::Annotation(_)) => {
                out.emit(event);
                return Ok(());
            }
            Event::LocalChat(chat) => chat.session_id(),
            Event::PermissionRequest(req) => {
                req.session_id.as_deref().ok_or_else(invalid_snapshot)?
            }
            Event::PermissionDismissed(dismissal) => {
                if let Some(id) = self.pending.remove(&dismissal.request_id) {
                    out.retire(&id, &dismissal.request_id);
                }
                out.emit(event);
                return Ok(());
            }
        };
        if let Some(visible) = &out.visible {
            if self
                .owners
                .get(id)
                .is_some_and(|owner| !visible.contains(owner))
            {
                return Ok(());
            }
        }
        let last = self.cursors.get(id).filter(|c| c.epoch == cursor.epoch);
        if last.is_some_and(|c| cursor.seq <= c.seq) {
            return Ok(());
        }
        if !last.is_some_and(|c| cursor.seq == c.seq + 1) {
            return self.recover(client, out, id).await;
        }
        self.cursors.insert(id.to_owned(), cursor);
        if let Event::PermissionRequest(req) = &event {
            if self
                .pending
                .insert(req.request_id.clone(), id.to_owned())
                .is_some()
            {
                return Ok(());
            }
        }
        out.emit(event);
        Ok(())
    }

    async fn restore(
        &mut self,
        client: &UdsChatRuntimeClient,
        out: &Output<'_>,
    ) -> Result<(), LocalChatSessionError> {
        let Snapshot::ActiveConversations(active) =
            client.query_snapshot(Query::ActiveConversations).await?
        else {
            return Err(invalid_snapshot());
        };
        let mut live = HashSet::new();
        for session in active {
            self.recover(client, out, &session.session_id).await?;
            live.insert(session.session_id);
        }
        self.owners.retain(|id, _| live.contains(id));
        self.cursors.retain(|id, _| live.contains(id));
        self.pending.retain(|request, id| {
            if live.contains(id) {
                return true;
            }
            out.retire(id, request);
            false
        });
        Ok(())
    }

    async fn recover(
        &mut self,
        client: &UdsChatRuntimeClient,
        out: &Output<'_>,
        id: &str,
    ) -> Result<(), LocalChatSessionError> {
        let Some(StreamFrame::Snapshot { epoch, seq, state }) =
            client.snapshot_with_cursor(id).await
        else {
            // A session can close between enumeration and snapshot.
            self.cursors.remove(id);
            return Ok(());
        };
        if state.session_id != id {
            return Err(invalid_snapshot());
        }
        self.owners
            .insert(id.to_owned(), state.conversation_id.clone());
        if let Some(app) = out.app {
            if !out
                .visible
                .as_ref()
                .is_some_and(|ids| ids.contains(&state.conversation_id))
            {
                self.cursors.remove(id);
                self.pending.retain(|_, backend| backend != id);
                return Ok(());
            }
            let active = state.turn_in_flight || state.pending_permission_count > 0;
            app.emit("local-chat-owner", (&state.conversation_id, id, active))
                .map_err(|_| invalid_snapshot())?;
        }
        self.replay(client, out, id, StreamCursor { epoch, seq })
            .await?;
        self.permissions(client, out, id).await
    }

    async fn replay(
        &mut self,
        client: &UdsChatRuntimeClient,
        out: &Output<'_>,
        id: &str,
        StreamCursor { epoch, seq }: StreamCursor,
    ) -> Result<(), LocalChatSessionError> {
        let mut after = self
            .cursors
            .get(id)
            .copied()
            .filter(|c| c.epoch == epoch && c.seq <= seq)
            .unwrap_or(StreamCursor { epoch, seq: 0 });
        while after.seq < seq {
            let Snapshot::Replay { cursor, events } = client
                .query_snapshot(Query::Replay {
                    backend_session_id: id.to_owned(),
                    after,
                })
                .await?
            else {
                return Err(invalid_snapshot());
            };
            if cursor.epoch != epoch
                || events.is_empty()
                || cursor.seq != after.seq + events.len() as u64
            {
                return Err(invalid_snapshot());
            }
            for event in events {
                if after.seq == seq {
                    break;
                }
                // Historical prompts may already have been answered. Only the
                // current generation's registry can authorize showing a card.
                if let Some(chat) = event {
                    out.emit(Event::LocalChat(chat));
                }
                after.seq += 1;
            }
            self.cursors.insert(id.to_owned(), after);
        }
        self.cursors.insert(id.to_owned(), after);
        Ok(())
    }

    async fn permissions(
        &mut self,
        client: &UdsChatRuntimeClient,
        out: &Output<'_>,
        id: &str,
    ) -> Result<(), LocalChatSessionError> {
        let Snapshot::PendingPermissions(entries) = client
            .query_snapshot(Query::PendingPermissions {
                conversation_id: id.to_owned(),
            })
            .await?
        else {
            return Err(invalid_snapshot());
        };
        self.pending.retain(|key, owner| {
            let keep = owner != id || entries.iter().any(|e| &e.event.request_id == key);
            if !keep {
                out.retire(id, key);
            }
            keep
        });
        for entry in entries {
            if self
                .pending
                .insert(entry.event.request_id.clone(), id.to_owned())
                .is_none()
            {
                out.emit(Event::PermissionRequest(entry.event));
            }
        }
        Ok(())
    }
}

fn invalid_snapshot() -> LocalChatSessionError {
    LocalChatSessionError::StartFailed("Inconsistent daemon replay snapshot".into())
}
