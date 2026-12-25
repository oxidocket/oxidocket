// SPDX-License-Identifier: MPL-2.0

//! Realtime event fan-out across pods.
//!
//! `publish` issues `pg_notify` — inside a transaction it is delivered only on
//! commit, so subscribers never see events for rolled-back changes. Each pod
//! runs one listener that relays to in-process subscribers (SSE streams).
//!
//! Delivery is routed by topic: each subscriber has its own bounded channel
//! ([`SUBSCRIBER_BUFFER`]) and only receives events on the topics it asked
//! for ([`Events::subscribe_topics`]). A burst on other topics, or another
//! subscriber falling behind, never makes it lag: only a subscriber that
//! itself misses events sees `Lagged` (and SSE clients a `resync`).

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgExecutor, PgPool, postgres::PgListener};
use tokio::sync::broadcast;
use utoipa::ToSchema;

pub const CHANNEL: &str = "oxidocket_events";
/// Events a subscriber may fall behind by before it lags (per subscriber).
pub const SUBSCRIBER_BUFFER: usize = 256;
/// Postgres caps NOTIFY payloads at 8000 bytes; events carry ids, not documents.
const MAX_PAYLOAD: usize = 7900;

/// A change notification. `topic` scopes delivery, e.g. `project:<uuid>`,
/// `issue:<uuid>`, `user:<uuid>`; `kind` says what happened, e.g. `issue.updated`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Event {
    /// Unique per change (`UUIDv7`, time-ordered). Publish the same change on
    /// several topics with [`Event::on_topic`] so every copy shares the id;
    /// clients dedupe on it instead of on payload contents.
    #[serde(default)]
    pub id: Option<uuid::Uuid>,
    pub topic: String,
    pub kind: String,
    #[serde(default)]
    pub data: Value,
}

impl Event {
    pub fn new(topic: impl Into<String>, kind: impl Into<String>, data: Value) -> Self {
        Self {
            id: Some(uuid::Uuid::now_v7()),
            topic: topic.into(),
            kind: kind.into(),
            data,
        }
    }

    /// The same event addressed to another topic.
    ///
    /// Invariant: events that share an `id` are one event, identical in
    /// `kind` and `data`, differing only in `topic`. Clients rely on it to
    /// handle a change once when they follow several topics (they dedupe on
    /// `id`), so never build a different event with a reused id; publish a
    /// new [`Event::new`] instead.
    #[must_use]
    pub fn on_topic(&self, topic: impl Into<String>) -> Self {
        Self {
            topic: topic.into(),
            ..self.clone()
        }
    }
}

#[derive(Clone)]
pub struct Events {
    /// Every event, for diagnostics and tests ([`Events::subscribe`]).
    all: broadcast::Sender<Event>,
    /// topic -> one sender per subscriber following it.
    routes: Arc<Mutex<HashMap<String, Vec<broadcast::Sender<Event>>>>>,
}

/// A subscriber whose topics can change ([`Events::set_topics`]).
pub struct Subscriber {
    tx: broadcast::Sender<Event>,
    pub rx: broadcast::Receiver<Event>,
}

impl Default for Events {
    fn default() -> Self {
        Self {
            all: broadcast::channel(1024).0,
            routes: Arc::default(),
        }
    }
}

impl Events {
    /// Every event on this pod, whatever its topic. For tests and
    /// diagnostics: a burst anywhere makes this receiver lag. Features
    /// follow topics with [`Events::subscribe_topics`].
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.all.subscribe()
    }

    /// Events on `topics` only, through this subscriber's own bounded
    /// channel. Dropping the receiver unsubscribes (lazily).
    pub fn subscribe_topics<I, T>(&self, topics: I) -> broadcast::Receiver<Event>
    where
        I: IntoIterator<Item = T>,
        T: Into<String>,
    {
        self.subscriber(topics).rx
    }

    /// Like [`Events::subscribe_topics`], for topics that change.
    pub fn subscriber<I, T>(&self, topics: I) -> Subscriber
    where
        I: IntoIterator<Item = T>,
        T: Into<String>,
    {
        let (tx, rx) = broadcast::channel(SUBSCRIBER_BUFFER);
        let subscriber = Subscriber { tx, rx };
        self.set_topics(&subscriber, topics);
        subscriber
    }

    /// Follow exactly `topics` from now on. Nothing is missed on a topic that
    /// is followed before and after.
    pub fn set_topics<I, T>(&self, subscriber: &Subscriber, topics: I)
    where
        I: IntoIterator<Item = T>,
        T: Into<String>,
    {
        let topics: HashSet<String> = topics.into_iter().map(Into::into).collect();
        let tx = &subscriber.tx;
        let mut routes = self
            .routes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Forget subscribers that went away (their topics may have been quiet).
        routes.retain(|topic, subs| {
            let kept = topics.contains(topic);
            subs.retain(|s| s.receiver_count() > 0 && (kept || !s.same_channel(tx)));
            !subs.is_empty()
        });
        for topic in topics {
            let subs = routes.entry(topic).or_default();
            if !subs.iter().any(|s| s.same_channel(tx)) {
                subs.push(tx.clone());
            }
        }
    }

    /// How many subscribers follow `topic` (tests).
    pub fn followers(&self, topic: &str) -> usize {
        let routes = self
            .routes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        routes.get(topic).map_or(0, |subs| {
            subs.iter().filter(|s| s.receiver_count() > 0).count()
        })
    }

    /// Publish via Postgres so every pod (including this one) receives it.
    pub async fn publish<'e>(&self, db: impl PgExecutor<'e>, event: &Event) -> sqlx::Result<()> {
        self.publish_many(db, std::slice::from_ref(event)).await
    }

    /// Publish several events in one round trip (e.g. a notification per
    /// recipient). Delivered in order, on commit.
    pub async fn publish_many<'e>(
        &self,
        db: impl PgExecutor<'e>,
        events: &[Event],
    ) -> sqlx::Result<()> {
        notify(db, events).await
    }

    /// Deliver directly to this pod's subscribers (used by tests and the listener).
    #[allow(clippy::needless_pass_by_value)] // callers hand over the event
    pub fn deliver_local(&self, event: Event) {
        // No subscribers is fine.
        let _ = self.all.send(event.clone());
        let mut routes = self
            .routes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(subs) = routes.get_mut(&event.topic) {
            subs.retain(|s| s.send(event.clone()).is_ok());
            if subs.is_empty() {
                routes.remove(&event.topic);
            }
        }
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

/// Send events through Postgres NOTIFY (delivered on commit when `db` is a
/// transaction). Needs no [`Events`] handle, so code that has none (the SSO
/// provisioning) can announce too.
pub async fn notify<'e>(db: impl PgExecutor<'e>, events: &[Event]) -> sqlx::Result<()> {
    if events.is_empty() {
        return Ok(());
    }
    let payloads = events
        .iter()
        .map(payload)
        .collect::<sqlx::Result<Vec<_>>>()?;
    sqlx::query(
        "SELECT pg_notify($1, p) FROM unnest($2::text[]) WITH ORDINALITY AS x(p, n) ORDER BY n",
    )
    .bind(CHANNEL)
    .bind(payloads)
    .execute(db)
    .await?;
    Ok(())
}

/// The NOTIFY payload: the event as JSON, without `data` if it is too big.
fn payload(event: &Event) -> sqlx::Result<String> {
    let json = serde_json::to_string(event).map_err(|e| sqlx::Error::Encode(Box::new(e)))?;
    if json.len() <= MAX_PAYLOAD {
        return Ok(json);
    }
    let slim = Event {
        data: Value::Null,
        ..event.clone()
    };
    serde_json::to_string(&slim).map_err(|e| sqlx::Error::Encode(Box::new(e)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn events_have_unique_ids_shared_across_topics() {
        let a = Event::new("project:1", "issue.updated", Value::Null);
        let b = Event::new("project:1", "issue.updated", Value::Null);
        assert!(a.id.is_some());
        assert_ne!(a.id, b.id, "two changes must be distinguishable");
        let copy = a.on_topic("issue:9");
        assert_eq!(copy.id, a.id);
        assert_eq!(copy.topic, "issue:9");
        let json = serde_json::to_value(&a).unwrap();
        assert!(json["id"].is_string());
    }

    #[tokio::test]
    async fn delivery_is_routed_by_topic_and_lag_stays_local() {
        let events = Events::default();
        let mut quiet = events.subscribe_topics(["user:quiet"]);
        let mut busy = events.subscribe_topics(["user:busy", "project:p"]);
        // A burst far beyond one subscriber's buffer, on other topics.
        for n in 0..(SUBSCRIBER_BUFFER * 5) {
            events.deliver_local(Event::new(
                "user:busy",
                "notification.created",
                json!({ "n": n }),
            ));
        }
        events.deliver_local(Event::new("user:quiet", "probe", Value::Null));
        // The quiet subscriber sees only its own event, and no lag.
        assert_eq!(quiet.try_recv().unwrap().kind, "probe");
        assert!(quiet.try_recv().is_err());
        // The busy one lagged (its own problem) and then keeps receiving.
        assert!(matches!(
            busy.try_recv(),
            Err(broadcast::error::TryRecvError::Lagged(_))
        ));
        // It catches up with what was kept, then follows along.
        assert_eq!(
            std::iter::from_fn(|| busy.try_recv().ok()).count(),
            SUBSCRIBER_BUFFER
        );
        events.deliver_local(Event::new("project:p", "issue.updated", Value::Null));
        assert_eq!(busy.try_recv().unwrap().kind, "issue.updated");
    }

    #[test]
    fn topics_can_change() {
        let events = Events::default();
        let mut s = events.subscriber(["a", "b"]);
        let other = events.subscribe_topics(["a"]);
        events.deliver_local(Event::new("b", "before", Value::Null));
        events.set_topics(&s, ["b", "c"]);
        for topic in ["a", "b", "c"] {
            events.deliver_local(Event::new(topic, "after", Value::Null));
        }
        let got = std::iter::from_fn(|| s.rx.try_recv().ok()).map(|e| e.topic);
        assert_eq!(got.collect::<Vec<_>>(), ["b", "b", "c"]);
        assert_eq!((events.followers("a"), events.followers("b")), (1, 1));
        drop(other);
    }

    #[test]
    fn dropped_subscribers_are_forgotten() {
        let events = Events::default();
        let rx = events.subscribe_topics(["a", "b"]);
        assert_eq!(events.followers("a"), 1);
        drop(rx);
        assert_eq!(events.followers("a"), 0);
        let _other = events.subscribe_topics(["c"]);
        assert!(
            events.routes.lock().unwrap().get("a").is_none(),
            "swept on subscribe"
        );
        events.deliver_local(Event::new("b", "x", Value::Null));
    }
}
