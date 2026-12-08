//! A tab-level DevTools stream owned by an embedder, such as a CEF browser.
//!
//! The embedder forwards outgoing messages to the one tab's DevTools API and
//! delivers its replies and events here. This never opens a socket, discovers
//! browsers, or attaches to other tabs. Call close when the tab is retired.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::{broadcast, oneshot};

use crate::{Cdp, CdpError, CdpEvent};

const COMMAND_TIMEOUT_MS: u64 = 10_000;
const MAX_PENDING: usize = 64;

type Reply = Result<Value, CdpError>;

struct State {
    next_id: i32,
    pending: HashMap<i32, oneshot::Sender<Reply>>,
    events: Option<broadcast::Sender<CdpEvent>>,
}

pub struct EmbeddedCdp {
    state: Mutex<State>,
    dispatch: Box<dyn Fn(Value) -> Result<(), CdpError> + Send + Sync>,
}

impl EmbeddedCdp {
    /// Dispatch must hand off the message without waiting for CEF or the renderer.
    /// The embedder can provide replies synchronously or on a different thread.
    pub fn new(dispatch: impl Fn(Value) -> Result<(), CdpError> + Send + Sync + 'static) -> Self {
        Self {
            state: Mutex::new(State {
                next_id: 0,
                pending: HashMap::new(),
                events: Some(broadcast::channel(128).0),
            }),
            dispatch: Box::new(dispatch),
        }
    }

    /// Accept a raw CDP reply or event from this tab's observer. Unknown and
    /// late replies are ignored, including replies after cancellation.
    pub fn receive(&self, mut message: Value) {
        let mut state = self.state.lock().unwrap();
        if let Some(id) = message["id"].as_i64().and_then(|id| i32::try_from(id).ok()) {
            if let Some(sender) = state.pending.remove(&id) {
                let result = match message["error"]["message"].as_str() {
                    Some(error) => Err(CdpError::Protocol(error.to_owned())),
                    None => Ok(message["result"].take()),
                };
                let _ = sender.send(result);
            }
        } else if let (Some(sender), Some(method)) =
            (&state.events, message["method"].as_str().map(str::to_owned))
        {
            let _ = sender.send(CdpEvent {
                method,
                session_id: message["sessionId"].as_str().map(str::to_owned),
                params: message["params"].take(),
            });
        }
    }

    pub fn close(&self) {
        let mut state = self.state.lock().unwrap();
        state.events.take();
        for (_, sender) in state.pending.drain() {
            let _ = sender.send(Err(CdpError::TargetClosed));
        }
    }
}

struct Pending<'a>(&'a EmbeddedCdp, i32);

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().pending.remove(&self.1);
    }
}

#[async_trait]
impl Cdp for EmbeddedCdp {
    async fn send(&self, method: &str, params: Value, session_id: Option<&str>) -> Reply {
        let (pending, reply) = {
            let mut state = self.state.lock().unwrap();
            if state.events.is_none() {
                return Err(CdpError::TargetClosed);
            }
            if state.pending.len() >= MAX_PENDING {
                return Err(CdpError::Protocol(
                    "The embedded tab has too many pending commands".into(),
                ));
            }
            let id = state.next_id.checked_add(1).ok_or(CdpError::TargetClosed)?;
            state.next_id = id;
            let (sender, receiver) = oneshot::channel();
            state.pending.insert(id, sender);
            (Pending(self, id), receiver)
        };
        let mut message = json!({"id": pending.1, "method": method, "params": params});
        if let Some(session_id) = session_id {
            message["sessionId"] = json!(session_id);
        }
        (self.dispatch)(message)?;
        tokio::time::timeout(Duration::from_millis(COMMAND_TIMEOUT_MS), reply)
            .await
            .map_err(|_| CdpError::Timeout(COMMAND_TIMEOUT_MS))?
            .map_err(|_| CdpError::TargetClosed)?
    }

    fn events(&self) -> broadcast::Receiver<CdpEvent> {
        match &self.state.lock().unwrap().events {
            Some(sender) => sender.subscribe(),
            None => broadcast::channel(1).1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::sync::mpsc;

    #[tokio::test]
    async fn embedded_replies_and_events_stay_on_the_tab_and_child_session() {
        let (send, mut receive) = mpsc::unbounded_channel();
        let tab = Arc::new(EmbeddedCdp::new(move |msg| {
            send.send(msg).map_err(|_| CdpError::Disconnected)
        }));
        let other = EmbeddedCdp::new(|_| Ok(()));
        let mut events = tab.events();
        let mut other_events = other.events();
        let call = tokio::spawn({
            let tab = tab.clone();
            async move {
                tab.send("Page.getFrameTree", json!({}), Some("iframe"))
                    .await
            }
        });
        let cmd = receive.recv().await.unwrap();
        assert_eq!(cmd["sessionId"], "iframe");
        tab.receive(
            json!({"method":"Page.frameNavigated","params":{"frame":{}}, "sessionId":"iframe"}),
        );
        let event = events.recv().await.unwrap();
        assert_eq!(event.method, "Page.frameNavigated");
        assert_eq!(event.session_id.as_deref(), Some("iframe"));
        assert!(matches!(
            other_events.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
        tab.receive(json!({"id":cmd["id"], "result":{"frameTree":{}}}));
        assert_eq!(call.await.unwrap().unwrap(), json!({"frameTree":{}}));
    }

    #[tokio::test]
    async fn embedded_close_and_cancellation_release_pending_commands() {
        let (send, mut receive) = mpsc::unbounded_channel();
        let tab = Arc::new(EmbeddedCdp::new(move |msg| {
            send.send(msg).map_err(|_| CdpError::Disconnected)
        }));
        let start = || {
            tokio::spawn({
                let tab = tab.clone();
                async move { tab.send("Page.enable", json!({}), None).await }
            })
        };
        let call = start();
        let cancelled = receive.recv().await.unwrap();
        call.abort();
        assert!(call.await.unwrap_err().is_cancelled());
        assert!(tab.state.lock().unwrap().pending.is_empty());
        let call = start();
        let active = receive.recv().await.unwrap();
        assert_ne!(active["id"], cancelled["id"]);
        tab.receive(json!({"id":cancelled["id"], "result":{}}));
        assert_eq!(tab.state.lock().unwrap().pending.len(), 1);
        let mut events = tab.events();
        tab.close();
        assert!(matches!(call.await.unwrap(), Err(CdpError::TargetClosed)));
        assert!(matches!(
            events.recv().await,
            Err(broadcast::error::RecvError::Closed)
        ));
        assert!(matches!(
            tab.send("Page.enable", json!({}), None).await,
            Err(CdpError::TargetClosed)
        ));
    }
}
