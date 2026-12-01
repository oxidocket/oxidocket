//! Realtime event fan-out across pods.
//!
//! `publish` issues `pg_notify` — inside a transaction it is delivered only on
//! commit, so subscribers never see events for rolled-back changes. Each pod
//! runs one listener that rebroadcasts to in-process subscribers (SSE streams).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgExecutor, PgPool, postgres::PgListener};
use tokio::sync::broadcast;
use utoipa::ToSchema;

pub const CHANNEL: &str = "oxidocket_events";
/// Postgres caps NOTIFY payloads at 8000 bytes; events carry ids, not documents.
const MAX_PAYLOAD: usize = 7900;

/// A change notification. `topic` scopes delivery, e.g. `project:<uuid>`,
/// `issue:<uuid>`, `user:<uuid>`; `kind` says what happened, e.g. `issue.updated`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Event {
    pub topic: String,
    pub kind: String,
    #[serde(default)]
    pub data: Value,
}

impl Event {
    pub fn new(topic: impl Into<String>, kind: impl Into<String>, data: Value) -> Self {
        Self {
            topic: topic.into(),
            kind: kind.into(),
            data,
        }
    }
}

#[derive(Clone)]
pub struct Events {
    tx: broadcast::Sender<Event>,
}

impl Default for Events {
    fn default() -> Self {
        Self {
            tx: broadcast::channel(1024).0,
        }
    }
}

impl Events {
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }

    /// Publish via Postgres so every pod (including this one) receives it.
    pub async fn publish<'e>(&self, db: impl PgExecutor<'e>, event: &Event) -> sqlx::Result<()> {
        let mut payload =
            serde_json::to_string(event).map_err(|e| sqlx::Error::Encode(Box::new(e)))?;
        if payload.len() > MAX_PAYLOAD {
            let slim = Event::new(&event.topic, &event.kind, Value::Null);
            payload = serde_json::to_string(&slim).map_err(|e| sqlx::Error::Encode(Box::new(e)))?;
        }
        sqlx::query("SELECT pg_notify($1, $2)")
            .bind(CHANNEL)
            .bind(payload)
            .execute(db)
            .await?;
        Ok(())
    }

    /// Deliver directly to this pod's subscribers (used by tests and the listener).
    pub fn deliver_local(&self, event: Event) {
        // No subscribers is fine.
        let _ = self.tx.send(event);
    }

    /// Run forever, relaying NOTIFY payloads to local subscribers. Reconnects
    /// automatically (PgListener re-LISTENs on reconnect).
    pub fn spawn_listener(&self, pool: PgPool) -> tokio::task::JoinHandle<()> {
        let this = self.clone();
        tokio::spawn(async move {
            loop {
                match PgListener::connect_with(&pool).await {
                    Ok(mut listener) => {
                        if let Err(e) = listener.listen_all([CHANNEL, super::jobs::CHANNEL]).await {
                            tracing::warn!(error = %e, "LISTEN failed");
                        } else {
                            while let Ok(n) = listener.recv().await {
                                if n.channel() == super::jobs::CHANNEL {
                                    super::jobs::wake();
                                    continue;
                                }
                                match serde_json::from_str::<Event>(n.payload()) {
                                    Ok(ev) => this.deliver_local(ev),
                                    Err(e) => tracing::warn!(error = %e, "bad event payload"),
                                }
                            }
                        }
                    }
                    Err(e) => tracing::warn!(error = %e, "event listener connect failed"),
                }
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
        })
    }
}
