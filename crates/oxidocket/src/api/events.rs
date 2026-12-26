// SPDX-License-Identifier: MPL-2.0

//! `GET /events/stream`: Server-Sent Events for the topics a client follows.
//!
//! Every topic is authorized when the stream opens and re-checked
//! periodically, so losing access ends the stream. A client that falls too far
//! behind (its own buffer overflowed; bursts on other topics never cause
//! this) gets a `resync` event and should
//! refetch what it shows. A comment heartbeat is sent after 15s of silence.

use std::{collections::HashSet, convert::Infallible, time::Duration};

use axum::{
    extract::State,
    http::HeaderMap,
    response::sse::{Event as SseEvent, KeepAlive, Sse},
};
use axum_extra::extract::CookieJar;
use futures_util::{Stream, StreamExt, stream};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use tokio::sync::broadcast::error::RecvError;
use utoipa::IntoParams;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    api::body::QueryParams,
    attachments,
    auth::{
        self, AuthUser,
        authz::{self, ProjectRole},
    },
    coord::{
        events::{Event, Events, Subscriber},
        shutdown::Shutdown,
    },
    error::{ApiError, ApiResult, Problem},
    pages,
    state::AppState,
    work::access,
};

pub const HEARTBEAT: Duration = Duration::from_secs(15);
const RECHECK: Duration = Duration::from_secs(60);
const MAX_TOPICS: usize = 100;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct StreamParams {
    /// Comma-separated topics: `project:<id>`, `issue:<id>`, `page:<id>`,
    /// `attachment:<id>` (its preview: `attachment.preview`), `user:<your id>`, `instance` (instance settings changed: refetch `GET /instance`).
    topics: String,
}

/// `instance` (instance settings: banner, maintenance, branding) has no id.
const INSTANCE: &str = crate::admin::settings::TOPIC;

/// The event topic string for a parsed topic.
fn topic_name(kind: &str, id: Uuid) -> String {
    if kind == INSTANCE {
        INSTANCE.to_owned()
    } else {
        format!("{kind}:{id}")
    }
}

fn parse_topics(raw: &str) -> ApiResult<Vec<(String, Uuid)>> {
    let mut out: Vec<(String, Uuid)> = Vec::new();
    for t in raw.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        let parsed = (t == INSTANCE)
            .then(|| (INSTANCE.to_owned(), Uuid::nil()))
            .or_else(|| {
                t.split_once(':')
                    .filter(|(kind, _)| {
                        matches!(*kind, "project" | "issue" | "page" | "attachment" | "user")
                    })
                    .and_then(|(kind, id)| Some((kind.to_owned(), Uuid::try_parse(id).ok()?)))
            });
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
async fn authorize(state: &AppState, user: &AuthUser, kind: &str, id: Uuid) -> ApiResult<()> {
    let db = &state.db;
    match kind {
        // Public information (`GET /instance`); any signed-in user may follow it.
        INSTANCE => Ok(()),
        "project" => authz::require_project_role(db, user, id, ProjectRole::Viewer)
            .await
            .map(drop),
        "issue" => access::issue(db, user, &id.to_string(), ProjectRole::Viewer)
            .await
            .map(drop),
        "page" => {
            let mut conn = db.acquire().await?;
            pages::access::page(&mut conn, user.id, &id.to_string(), ProjectRole::Viewer)
                .await
                .map(drop)
        }
        "attachment" => attachments::store::readable(db, &state.config.secret_key, user.id, id)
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
        if let Some(raw) = auth::bearer(headers) {
            return Some(Self::Token(auth::token::hash(raw)));
        }
        CookieJar::from_headers(headers)
            .get(auth::SESSION_COOKIE)
            .map(|c| Self::Session(c.value().to_owned()))
    }

    async fn is_valid(&self, db: &PgPool) -> ApiResult<bool> {
        Ok(match self {
            Self::Token(hash) => {
                sqlx::query_scalar(concat!(
                    "SELECT EXISTS (SELECT 1 FROM api_tokens t WHERE t.token_hash = $1 AND ",
                    auth::token_policy::active!(),
                    ")"
                ))
                .bind(hash)
                .fetch_one(db)
                .await?
            }
            Self::Session(raw) => auth::session::lookup_user_id(db, raw).await?.is_some(),
        })
    }
}

/// Events that can change who may see what: re-check access at once.
const ACCESS_EVENTS: [&str; 7] = [
    "member.removed",
    "member.updated",
    "project.updated",
    "issue.deleted",
    // To the trash, which viewers cannot see, or for good.
    "page.deleted",
    "token.revoked",
    "session.revoked",
];

/// A page moved to another project, with other members. (Moves in a project
/// are frequent and change nobody's access.)
fn left_project(ev: &Event) -> bool {
    ev.kind == "page.moved"
        && ev.data["fields"]
            .as_array()
            .is_some_and(|fields| fields.iter().any(|f| f == "project"))
}

async fn authorize_all(
    state: &AppState,
    user: &AuthUser,
    topics: &[(String, Uuid)],
) -> ApiResult<()> {
    let active: bool = sqlx::query_scalar("SELECT is_active FROM users WHERE id = $1")
        .bind(user.id)
        .fetch_optional(&state.db)
        .await?
        .unwrap_or(false);
    if !active {
        return Err(ApiError::Unauthenticated);
    }
    for (kind, id) in topics {
        authorize(state, user, kind, *id)
            .await
            .map_err(|e| match e {
                ApiError::NotFound(_) => {
                    ApiError::not_found(format!("topic {}", topic_name(kind, *id)))
                }
                other => other,
            })?;
    }
    Ok(())
}

fn sse_event(kind: &str, data: &serde_json::Value) -> SseEvent {
    SseEvent::default().event(kind).data(data.to_string())
}

/// The topics of the followed projects, and of the projects that the followed
/// issues, pages and attachments are in.
async fn projects_of(db: &PgPool, topics: &[(String, Uuid)]) -> ApiResult<HashSet<String>> {
    let ids_of = |kind: &str| -> Vec<Uuid> {
        let of_kind = topics.iter().filter(|(k, _)| k == kind);
        of_kind.map(|(_, id)| *id).collect()
    };
    let found: Vec<Uuid> = sqlx::query_scalar(
        "SELECT project_id FROM issues WHERE id = ANY($1)
         UNION SELECT project_id FROM pages WHERE id = ANY($2)
         UNION SELECT project_id FROM attachments WHERE id = ANY($3)",
    )
    .bind(ids_of("issue"))
    .bind(ids_of("page"))
    .bind(ids_of("attachment"))
    .fetch_all(db)
    .await?;
    let projects = found.into_iter().chain(ids_of("project"));
    Ok(projects.map(|id| format!("project:{id}")).collect())
}

struct Subscription {
    events: Events,
    from: Subscriber,
    /// `project:<id>` of every followed project and of every followed issue's
    /// and page's project: their access changes (e.g. going private) re-check at once.
    /// Followed pages can move to another one: see [`Self::watch`].
    watched_projects: HashSet<String>,
    /// Ends the stream on SIGTERM, so open streams do not hold up graceful
    /// shutdown (clients reconnect to another pod).
    shutdown: Shutdown,
    topics: HashSet<String>,
    parsed: Vec<(String, Uuid)>,
    state: AppState,
    user: AuthUser,
    credential: Option<Credential>,
    recheck: tokio::time::Interval,
    done: bool,
}

impl Subscription {
    /// Could `ev` change what this subscriber may see? (A membership change
    /// of this user anywhere, or an access-relevant change on a followed topic.)
    fn affects_access(&self, ev: &Event) -> bool {
        (ACCESS_EVENTS.contains(&ev.kind.as_str()) || left_project(ev))
            && (self.watched_projects.contains(&ev.topic)
                || self.topics.contains(&ev.topic)
                || ev.topic == format!("user:{}", self.user.id)
                || ev.data["user_id"].as_str() == Some(self.user.id.to_string().as_str()))
    }

    /// Watch the projects that the followed issues and pages are in now. Look
    /// again after subscribing: a page may have moved on before.
    async fn watch(&mut self) -> ApiResult<()> {
        loop {
            let now = projects_of(&self.state.db, &self.parsed).await?;
            if now == self.watched_projects {
                return Ok(());
            }
            // The topics delivered, plus those only watched for access changes
            // (these projects, and our own `user:` topic).
            let own = format!("user:{}", self.user.id);
            let all = self.topics.iter().chain(&now).cloned().chain([own]);
            self.events.set_topics(&self.from, all);
            self.watched_projects = now;
        }
    }

    /// Whether the user can see every topic. What changes that from now on is
    /// noticed, as the projects are watched before.
    async fn authorize(&mut self) -> ApiResult<()> {
        self.watch().await?;
        authorize_all(&self.state, &self.user, &self.parsed).await
    }

    /// Still allowed? Otherwise the `revoked` event that ends the stream.
    async fn still_allowed(&mut self) -> Option<SseEvent> {
        let credential_ok = match &self.credential {
            Some(c) => c.is_valid(&self.state.db).await.unwrap_or(false),
            None => true,
        };
        let result = if credential_ok {
            self.authorize().await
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
        if self.shutdown.is_triggered() {
            self.done = true;
            return Some((Ok(sse_event("shutdown", &json!({}))), self));
        }
        loop {
            tokio::select! {
                () = self.shutdown.triggered() => {
                    self.done = true;
                    return Some((Ok(sse_event("shutdown", &json!({}))), self));
                }
                msg = self.from.rx.recv() => match msg {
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
                        // One of them may have been about access.
                        if let Some(revoked) = self.still_allowed().await {
                            return Some((Ok(revoked), self));
                        }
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
    let topics: HashSet<String> = parsed.iter().map(|(k, id)| topic_name(k, *id)).collect();
    let own = [format!("user:{}", user.id)];
    let mut recheck = tokio::time::interval(RECHECK);
    recheck.reset(); // the first tick would fire immediately
    let mut sub = Subscription {
        events: state.events.clone(),
        from: state.events.subscriber(own.iter().chain(&topics).cloned()),
        shutdown: state.shutdown.clone(),
        watched_projects: HashSet::new(),
        topics,
        parsed,
        state,
        user,
        credential: Credential::from_headers(&headers),
        recheck,
        done: false,
    };
    // Before replying, so nothing published after `ready` is missed.
    sub.authorize().await?;
    let ready = sse_event("ready", &json!({ "topics": sub.topics }));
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
        assert!(parse_topics(&format!("attachment:{id}")).is_ok());
        assert!(parse_topics(&format!("board:{id}")).is_err());
        let instance = parse_topics(&format!("instance, project:{id}")).unwrap();
        assert_eq!(instance[0].0, "instance");
        assert!(parse_topics("instance:x").is_err());
    }
}
