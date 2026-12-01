//! `GET /events/stream`: Server-Sent Events for the topics a client follows.
//!
//! Every topic is authorized when the stream opens and re-checked
//! periodically, so losing access ends the stream. A client that falls too far
//! behind (its broadcast buffer overflowed) gets a `resync` event and should
//! refetch what it shows. A comment heartbeat is sent after 15s of silence.

use std::{collections::HashSet, convert::Infallible, sync::LazyLock, time::Duration};

use axum::{
    extract::State,
    http::{HeaderMap, header},
    response::sse::{Event as SseEvent, KeepAlive, Sse},
};
use axum_extra::extract::CookieJar;
use futures_util::{Stream, StreamExt, stream};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use tokio::sync::{
    broadcast::{self, error::RecvError},
    watch,
};
use utoipa::IntoParams;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    api::body::QueryParams,
    auth::{
        self, AuthUser,
        authz::{self, ProjectRole},
    },
    coord::events::Event,
    error::{ApiError, ApiResult, Problem},
    state::AppState,
    work::access,
};

pub const HEARTBEAT: Duration = Duration::from_secs(15);
const RECHECK: Duration = Duration::from_secs(60);
const MAX_TOPICS: usize = 100;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct StreamParams {
    /// Comma-separated topics: `project:<id>`, `issue:<id>`, `user:<your id>`.
    topics: String,
}

fn parse_topics(raw: &str) -> ApiResult<Vec<(String, Uuid)>> {
    let mut out: Vec<(String, Uuid)> = Vec::new();
    for t in raw.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        let parsed = t
            .split_once(':')
            .filter(|(kind, _)| matches!(*kind, "project" | "issue" | "user"))
            .and_then(|(kind, id)| Some((kind.to_owned(), Uuid::try_parse(id).ok()?)));
        let Some(topic) = parsed else {
            return Err(ApiError::invalid("topics", format!("invalid topic {t:?}")));
        };
        if !out.contains(&topic) {
            out.push(topic);
        }
    }
    if out.is_empty() || out.len() > MAX_TOPICS {
        return Err(ApiError::invalid(
            "topics",
            format!("give 1-{MAX_TOPICS} topics"),
        ));
    }
    Ok(out)
}

/// Can `user` follow this topic? Invisible or unknown resources are 404.
async fn authorize(db: &PgPool, user: &AuthUser, kind: &str, id: Uuid) -> ApiResult<()> {
    match kind {
        "project" => authz::require_project_role(db, user, id, ProjectRole::Viewer)
            .await
            .map(drop),
        "issue" => access::issue(db, user, &id.to_string(), ProjectRole::Viewer)
            .await
            .map(drop),
        _ if id == user.id => Ok(()),
        _ => Err(ApiError::not_found("topic")),
    }
}

/// The credential a stream was opened with, so it can be re-validated: a
/// revoked token or expired session ends the stream.
#[derive(Clone)]
enum Credential {
    /// SHA-256 of the API token.
    Token(Vec<u8>),
    /// Raw session cookie value.
    Session(String),
}

impl Credential {
    fn from_headers(headers: &HeaderMap) -> Option<Self> {
        if let Some(raw) = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
        {
            return Some(Self::Token(auth::token::hash(raw.trim())));
        }
        CookieJar::from_headers(headers)
            .get(auth::SESSION_COOKIE)
            .map(|c| Self::Session(c.value().to_owned()))
    }

    async fn is_valid(&self, db: &PgPool) -> ApiResult<bool> {
        Ok(match self {
            Self::Token(hash) => {
                sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM api_tokens WHERE token_hash = $1
                                   AND revoked_at IS NULL
                                   AND (expires_at IS NULL OR expires_at > now()))",
                )
                .bind(hash)
                .fetch_one(db)
                .await?
            }
            Self::Session(raw) => auth::session::lookup(db, raw).await?.is_some(),
        })
    }
}

/// Events that can change who may see what: re-check access at once.
const ACCESS_EVENTS: [&str; 4] = [
    "member.removed",
    "member.updated",
    "project.updated",
    "issue.deleted",
];

async fn authorize_all(db: &PgPool, user: &AuthUser, topics: &[(String, Uuid)]) -> ApiResult<()> {
    let active: bool = sqlx::query_scalar("SELECT is_active FROM users WHERE id = $1")
        .bind(user.id)
        .fetch_optional(db)
        .await?
        .unwrap_or(false);
    if !active {
        return Err(ApiError::Unauthenticated);
    }
    for (kind, id) in topics {
        authorize(db, user, kind, *id).await.map_err(|e| match e {
            ApiError::NotFound(_) => ApiError::not_found(format!("topic {kind}:{id}")),
            other => other,
        })?;
    }
    Ok(())
}

fn sse_event(kind: &str, data: &serde_json::Value) -> SseEvent {
    SseEvent::default().event(kind).data(data.to_string())
}

/// Flipped once when the process starts shutting down, so open streams end
/// (clients reconnect to another pod) instead of holding up graceful shutdown.
static SHUTDOWN: LazyLock<watch::Sender<bool>> = LazyLock::new(|| watch::Sender::new(false));

/// End every open event stream with a `shutdown` event. Call on SIGTERM.
pub fn begin_shutdown() {
    SHUTDOWN.send_replace(true);
}

struct Subscription {
    rx: broadcast::Receiver<Event>,
    shutdown: watch::Receiver<bool>,
    topics: HashSet<String>,
    parsed: Vec<(String, Uuid)>,
    db: PgPool,
    user: AuthUser,
    credential: Option<Credential>,
    recheck: tokio::time::Interval,
    done: bool,
}

impl Subscription {
    /// Could `ev` change what this subscriber may see? (A membership change
    /// of this user anywhere, or an access-relevant change on a followed topic.)
    fn affects_access(&self, ev: &Event) -> bool {
        ACCESS_EVENTS.contains(&ev.kind.as_str())
            && (self.topics.contains(&ev.topic)
                || ev.data["user_id"].as_str() == Some(self.user.id.to_string().as_str()))
    }

    /// Still allowed? Otherwise the `revoked` event that ends the stream.
    async fn still_allowed(&mut self) -> Option<SseEvent> {
        let credential_ok = match &self.credential {
            Some(c) => c.is_valid(&self.db).await.unwrap_or(false),
            None => true,
        };
        let result = if credential_ok {
            authorize_all(&self.db, &self.user, &self.parsed).await
        } else {
            Err(ApiError::Unauthenticated)
        };
        result.err().map(|e| {
            self.done = true;
            sse_event("revoked", &json!({ "reason": e.to_string() }))
        })
    }

    async fn next(mut self) -> Option<(Result<SseEvent, Infallible>, Self)> {
        if self.done {
            return None;
        }
        if *self.shutdown.borrow_and_update() {
            self.done = true;
            return Some((Ok(sse_event("shutdown", &json!({}))), self));
        }
        loop {
            tokio::select! {
                _ = self.shutdown.changed() => {
                    self.done = true;
                    return Some((Ok(sse_event("shutdown", &json!({}))), self));
                }
                msg = self.rx.recv() => match msg {
                    Ok(ev) => {
                        if self.affects_access(&ev)
                            && let Some(revoked) = self.still_allowed().await
                        {
                            return Some((Ok(revoked), self));
                        }
                        if self.topics.contains(&ev.topic) {
                            let data = serde_json::to_value(&ev).unwrap_or_default();
                            return Some((Ok(sse_event(&ev.kind, &data)), self));
                        }
                    }
                    Err(RecvError::Lagged(missed)) => {
                        let data = json!({ "missed": missed });
                        return Some((Ok(sse_event("resync", &data)), self));
                    }
                    Err(RecvError::Closed) => return None,
                },
                _ = self.recheck.tick() => {
                    if let Some(revoked) = self.still_allowed().await {
                        return Some((Ok(revoked), self));
                    }
                }
            }
        }
    }
}

/// Subscribe to realtime events (`text/event-stream`). Each message is
/// `event: <kind>` with `data: <Event JSON>`. The first message is `ready`;
/// `resync` means events were dropped and the client should refetch;
/// `revoked` means access was lost and `shutdown` that the server is
/// stopping; both end the stream (reconnect after `shutdown`).
#[utoipa::path(
    get, path = "/events/stream", tag = "events", operation_id = "streamEvents",
    params(StreamParams),
    responses(
        (status = 200, content_type = "text/event-stream", body = Event),
        (status = 401, body = Problem), (status = 404, body = Problem), (status = 422, body = Problem)
    )
)]
async fn stream_events(
    State(state): State<AppState>,
    user: AuthUser,
    headers: HeaderMap,
    QueryParams(params): QueryParams<StreamParams>,
) -> ApiResult<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>> {
    let parsed = parse_topics(&params.topics)?;
    authorize_all(&state.db, &user, &parsed).await?;
    // Subscribe before replying so nothing published after `ready` is missed.
    let rx = state.events.subscribe();
    let topics: HashSet<String> = parsed.iter().map(|(k, id)| format!("{k}:{id}")).collect();
    let ready = sse_event("ready", &json!({ "topics": topics }));
    let mut recheck = tokio::time::interval(RECHECK);
    recheck.reset(); // the first tick would fire immediately
    let sub = Subscription {
        rx,
        shutdown: SHUTDOWN.subscribe(),
        topics,
        parsed,
        db: state.db.clone(),
        user,
        credential: Credential::from_headers(&headers),
        recheck,
        done: false,
    };
    let stream =
        stream::once(async move { Ok(ready) }).chain(stream::unfold(sub, Subscription::next));
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(HEARTBEAT).text("heartbeat")))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(stream_events))
}

#[cfg(test)]
mod tests {
    use super::parse_topics;

    #[test]
    fn parses_and_validates_topics() {
        let id = uuid::Uuid::now_v7();
        let ok = parse_topics(&format!("project:{id}, issue:{id},project:{id}")).unwrap();
        assert_eq!(ok.len(), 2);
        assert!(parse_topics("").is_err());
        assert!(parse_topics("project:nope").is_err());
        assert!(parse_topics(&format!("board:{id}")).is_err());
    }
}
