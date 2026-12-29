// SPDX-License-Identifier: MPL-2.0

//! Attachments: upload a file to a project, read it, delete it. Who may do
//! what, and how files are stored, is in [`crate::attachments`].

use std::{ops::Range, time::Duration};

use axum::{
    Json,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    admin::settings,
    api::{
        body::QueryParams,
        conditional::{self, Part},
        pagination::{Page, PageParams},
    },
    attachments::{
        media, name,
        previews::{self, Preview, PreviewState},
        store::{self, Attachment, UnusedAttachment},
    },
    audit,
    auth::{AuthUser, authz::ProjectRole},
    bodies,
    chunks::{Chunker, Turns},
    connections,
    error::{ApiError, ApiResult, Problem},
    pieces::{Pieces, Sent},
    state::AppState,
    work::access::{self, ProjectKind},
};

const TAG: &str = "attachments";
/// How long an upload may pause. Its place among the uploads of its sender,
/// and the space reserved for it, are free again after that.
const IDLE: Duration = Duration::from_secs(30);
/// Uploads are refused while the files of one person in a project that no text
/// has used yet take as much as this many files of the largest allowed size.
const UNUSED_FILES: u64 = 10;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct UploadParams {
    /// The file name, if it is not in `Content-Disposition`. Proxies may log
    /// the query, so prefer the header: names can be personal.
    pub name: Option<String>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct DeleteParams {
    /// Delete it only if no text refers to it, old versions of pages and pages
    /// in the trash included: otherwise 409
    /// `attachment_in_use`. Use it for files from the list of unused files,
    /// because someone may have used one since.
    #[serde(default)]
    pub unused_only: bool,
}

/// How much space the attachments of a project take, and the limits.
#[derive(Debug, Serialize, ToSchema)]
pub struct AttachmentUsage {
    pub files: i64,
    /// Uploads in progress count with their full size.
    pub bytes: i64,
    pub max_bytes: u64,
    /// The largest file.
    pub max_file_bytes: u64,
}

/// The next piece of an upload; an error if none comes for [`IDLE`].
async fn next_piece<E: std::fmt::Display>(
    body: &mut (impl Stream<Item = Result<Bytes, E>> + Unpin),
) -> ApiResult<Option<Bytes>> {
    match tokio::time::timeout(IDLE, body.next()).await {
        Ok(piece) => piece
            .transpose()
            .map_err(|e| ApiError::bad_request(format!("the upload failed: {e}"))),
        Err(_) => Err(ApiError::bad_request(format!(
            "the upload stopped for {} seconds",
            IDLE.as_secs()
        ))),
    }
}

/// Upload a file to a project (members). Send the bytes as the body and the
/// name in `Content-Disposition` (`attachment; filename*=UTF-8''...`) or
/// `?name=`. The type is found from the content; a `Content-Type` is ignored.
/// Until a text of the project refers to the file by its `content_url`, only
/// you can read it, and after 30 days without a reference it is deleted.
#[utoipa::path(
    post, path = "/projects/{key}/attachments", tag = TAG, operation_id = "uploadAttachment",
    params(
        ("key" = String, Path, description = access::PROJECT_OR_SPACE),
        UploadParams,
        ("Content-Disposition" = Option<String>, Header, description = "`attachment; filename*=UTF-8''report.pdf`"),
        ("Content-Length" = Option<u64>, Header, description = "Without it, space for the largest allowed file must be free in the project"),
    ),
    request_body(content = Vec<u8>, content_type = "application/octet-stream", description = "The file"),
    responses(
        (status = 201, body = Attachment),
        (status = 403, body = Problem),
        (status = 404, body = Problem),
        (status = 409, body = Problem, description = "`attachment_quota_exceeded`: the project has no room for it; `unused_quota_exceeded`: your files in the project that no text has used yet would take more than 10 times the largest file; or the project is archived"),
        (status = 413, body = Problem, description = "Larger than a file may be"),
        (status = 422, body = Problem, description = "No name, no content, or a multipart form"),
        (status = 429, body = Problem, description = "You already have 4 uploads in progress"),
    )
)]
async fn upload_attachment(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
    QueryParams(params): QueryParams<UploadParams>,
    req: Request,
) -> ApiResult<(StatusCode, Json<Attachment>)> {
    let project = access::active_project(&state.db, &user, &key, ProjectRole::Member).await?;
    let headers = req.headers();
    let header = |name| headers.get(name).and_then(|v| v.to_str().ok());
    if header(header::CONTENT_TYPE).is_some_and(|t| t.starts_with("multipart/")) {
        return Err(ApiError::invalid(
            "file",
            "must be the request body itself, not a multipart form",
        ));
    }
    let name = params
        .name
        .or_else(|| name::from_headers(headers))
        .ok_or_else(|| {
            ApiError::invalid("name", "is required, in Content-Disposition or as ?name=")
        })?;
    let limits = settings::current(&state).await?;
    let max = limits.settings.max_attachment_bytes();
    let too_large = || {
        ApiError::TooLarge(format!(
            "the file is larger than the limit of {} MiB",
            max >> 20
        ))
    };
    let declared: Option<u64> = header(header::CONTENT_LENGTH).and_then(|v| v.parse().ok());
    let reserved = declared.unwrap_or(max);
    if reserved > max {
        return Err(too_large());
    }
    let secret = &state.config.secret_key;
    let upload = store::begin(
        &state.db,
        secret,
        project.id,
        user.id,
        &name::clean(&name),
        reserved,
        store::Quota {
            project: limits.settings.max_project_attachments_bytes(),
            unused: UNUSED_FILES * max,
        },
    )
    .await?;

    // Nothing but `upload` and one chunk is held while the client sends.
    let mut body = req.into_body().into_data_stream();
    let mut chunker = Chunker::default();
    let mut hash = Sha256::new();
    let mut size = 0u64;
    let mut media_type = None;
    while let Some(mut piece) = next_piece(&mut body).await? {
        size += piece.len() as u64;
        if size > reserved {
            return Err(too_large());
        }
        hash.update(&piece);
        while chunker.fill(&mut piece) {
            let (seq, chunk) = chunker.chunk();
            media_type.get_or_insert_with(|| media::detect(chunk));
            upload.put(secret, seq, chunk).await?;
            chunker.next();
        }
    }
    if size == 0 {
        return Err(ApiError::invalid("file", "is empty"));
    }
    let (seq, rest) = chunker.chunk();
    let media_type = media_type.unwrap_or_else(|| media::detect(rest));
    if !rest.is_empty() {
        upload.put(secret, seq, rest).await?;
    }
    // An upload can take minutes: the sender may have lost access meanwhile.
    access::active_project(
        &state.db,
        &user,
        &project.id.to_string(),
        ProjectRole::Member,
    )
    .await?;
    let id = upload
        .finish(media_type, size, &hex::encode(hash.finalize()))
        .await?;
    let attachment = store::readable(&state.db, secret, user.viewer(), id).await?;
    Ok((StatusCode::CREATED, Json(attachment)))
}

/// The space a project's attachments take, and the limits.
#[utoipa::path(
    get, path = "/projects/{key}/attachments/usage", tag = TAG, operation_id = "getAttachmentUsage",
    params(("key" = String, Path, description = access::PROJECT_OR_SPACE)),
    responses((status = 200, body = AttachmentUsage), (status = 404, body = Problem))
)]
async fn attachment_usage(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
) -> ApiResult<Json<AttachmentUsage>> {
    let project = access::project_or_space(&state.db, &user, &key, ProjectRole::Viewer).await?;
    let (files, bytes) = store::usage(&state.db, project.id).await?;
    let limits = settings::current(&state).await?;
    Ok(Json(AttachmentUsage {
        files,
        bytes,
        max_bytes: limits.settings.max_project_attachments_bytes(),
        max_file_bytes: limits.settings.max_attachment_bytes(),
    }))
}

/// The files of a project that no text refers to, oldest first: yours, or as a
/// project administrator everyone's. Only their uploaders can read them, so the
/// names are not here. To delete one, use `?unused_only=true`.
#[utoipa::path(
    get, path = "/projects/{key}/attachments/unused", tag = TAG, operation_id = "listUnusedAttachments",
    params(("key" = String, Path, description = access::PROJECT_OR_SPACE), PageParams),
    responses(
        (status = 200, body = Page<UnusedAttachment>),
        (status = 404, body = Problem),
    )
)]
async fn unused_attachments(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
    QueryParams(page): QueryParams<PageParams>,
) -> ApiResult<Json<Page<UnusedAttachment>>> {
    let project = access::project_or_space(&state.db, &user, &key, ProjectRole::Viewer).await?;
    let everyone = project.role >= ProjectRole::Admin;
    let limit = page.limit();
    let rows = store::unused(
        &state.db,
        &state.config.secret_key,
        project.id,
        (!everyone).then_some(user.id),
        page.after()?,
        i64::from(limit) + 1,
    )
    .await?;
    Ok(Json(Page::from_rows(rows, limit, |f| f.id)))
}

/// An attachment without its content. You can read it if you can read
/// something that refers to it (an issue, a comment, a page or one of its
/// versions; for pages in the trash as a member), or if you uploaded it and
/// nothing does. What refers to it does not count while its area is off.
#[utoipa::path(
    get, path = "/attachments/{id}", tag = TAG, operation_id = "getAttachment",
    params(("id" = Uuid, Path, description = "Attachment id")),
    responses((status = 200, body = Attachment), (status = 404, body = Problem))
)]
async fn get_attachment(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Attachment>> {
    Ok(Json(
        store::readable(&state.db, &state.config.secret_key, user.viewer(), id).await?,
    ))
}

/// The content of an attachment. PNG, JPEG, GIF, WebP and AVIF images are
/// sent `inline`, everything else as a download. Supports `If-None-Match` and
/// a single `Range`.
#[utoipa::path(
    get, path = "/attachments/{id}/content", tag = TAG, operation_id = "getAttachmentContent",
    params(
        ("id" = Uuid, Path, description = "Attachment id"),
        ("If-None-Match" = Option<String>, Header, description = "ETag of a previous response"),
        ("Range" = Option<String>, Header, description = "One range, e.g. `bytes=0-1023`"),
        ("If-Range" = Option<String>, Header, description = "The ETag the range belongs to"),
    ),
    responses(
        (status = 200, body = Vec<u8>, content_type = "application/octet-stream", headers(("ETag" = String, description = "Strong validator"))),
        (status = 206, body = Vec<u8>, content_type = "application/octet-stream", description = "The range"),
        (status = 304, description = "Not modified"),
        (status = 404, body = Problem),
        (status = 416, body = Problem, description = "The file has no such bytes"),
    )
)]
async fn attachment_content(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    method: Method,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let key = &state.config.secret_key;
    let file = store::readable(&state.db, key, user.viewer(), id).await?;
    send_file(&state, &file, &method, &headers, To::person(&state, &user))
}

/// Whom a file is sent to, and the pieces that they share with others.
#[derive(Clone, Copy)]
pub(super) struct To<'a> {
    pub pieces: &'a Pieces,
    pub id: Uuid,
}

impl<'a> To<'a> {
    fn person(state: &'a AppState, user: &AuthUser) -> Self {
        Self {
            pieces: &state.answers.pieces,
            id: user.id,
        }
    }
}

/// The content of a file that they may read.
pub(super) fn send_file(
    state: &AppState,
    file: &Attachment,
    method: &Method,
    headers: &HeaderMap,
    to: To<'_>,
) -> ApiResult<Response> {
    let key = &state.config.secret_key;
    let content = Content {
        sha256: &file.sha256,
        size: file.size_bytes.unsigned_abs(),
        media_type: &file.media_type,
        disposition: name::disposition(file.inline, &file.name),
    };
    content.send(method, headers, to, |range, turns| {
        Body::from_stream(store::stream(
            state.db.clone(),
            key.clone(),
            file,
            range,
            turns,
        ))
    })
}

/// A file to send, whoever may read it.
struct Content<'a> {
    sha256: &'a str,
    size: u64,
    media_type: &'a str,
    disposition: HeaderValue,
}

impl Content<'_> {
    /// Answer a GET or HEAD request, with what it says about a copy it has and
    /// the range it wants. `body` reads the bytes, each piece in its turn.
    fn send(
        self,
        method: &Method,
        headers: &HeaderMap,
        to: To<'_>,
        body: impl FnOnce(Range<u64>, Turns) -> Body,
    ) -> ApiResult<Response> {
        let size = self.size;
        let etag = format!("\"{}\"", self.sha256);
        let part = if conditional::not_modified(headers, &etag) {
            None
        } else if *method == Method::GET {
            Some(conditional::part(headers, &etag, size))
        } else {
            Some(Part::Whole)
        };
        let (status, range) = match part {
            None => (StatusCode::NOT_MODIFIED, None),
            Some(Part::Whole) => (StatusCode::OK, Some(0..size)),
            Some(Part::Bytes(range)) => (StatusCode::PARTIAL_CONTENT, Some(range)),
            Some(Part::Unsatisfiable) => {
                let mut res = ApiError::RangeNotSatisfiable.into_response();
                res.headers_mut()
                    .insert(header::CONTENT_RANGE, value(&format!("bytes */{size}"))?);
                return Ok(res);
            }
        };
        let mut res = status.into_response();
        let h = res.headers_mut();
        h.insert(header::ETAG, value(&etag)?);
        // Kept by the browser, but asked about each time: access can end.
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-cache"),
        );
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("sandbox; default-src 'none'"),
        );
        h.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        let Some(range) = range else { return Ok(res) };
        h.insert(header::CONTENT_TYPE, value(self.media_type)?);
        h.insert(header::CONTENT_DISPOSITION, self.disposition);
        h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        h.insert(
            header::CONTENT_LENGTH,
            HeaderValue::from(range.end - range.start),
        );
        // Keeps the compression layer from buffering and re-encoding the file.
        h.insert(
            header::CONTENT_ENCODING,
            HeaderValue::from_static("identity"),
        );
        if status == StatusCode::PARTIAL_CONTENT {
            let sent = format!("bytes {}-{}/{size}", range.start, range.end - 1);
            h.insert(header::CONTENT_RANGE, value(&sent)?);
        }
        if *method == Method::GET {
            let sent = Sent::default();
            let turns = Turns {
                pieces: to.pieces.clone(),
                person: to.id,
                sent: sent.clone(),
            };
            *res.body_mut() = body(range, turns);
            connections::sends_file(&mut res, sent);
        }
        Ok(res)
    }
}

/// The preview of an attachment: whether there is a PDF of it to show, and
/// where. A PDF is its own preview. Office documents are converted, if this
/// instance has a converter; this request never starts that. Follow the topic
/// `attachment:<id>` of the event stream (`attachment.preview`) for changes.
#[utoipa::path(
    get, path = "/attachments/{id}/preview", tag = TAG, operation_id = "getAttachmentPreview",
    params(("id" = Uuid, Path, description = "Attachment id")),
    responses((status = 200, body = Preview), (status = 404, body = Problem))
)]
async fn get_preview(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Preview>> {
    let file = store::readable(&state.db, &state.config.secret_key, user.viewer(), id).await?;
    Ok(Json(previews::of(&state, &file).await?))
}

/// Ask for the preview of an office document, if it is `available` (or failed
/// as `unavailable` before `retry_at`). Otherwise this changes nothing, so it
/// is safe to repeat. Everyone who can read the attachment can ask. Do it when
/// somebody wants to see the preview: conversions wait for each other.
#[utoipa::path(
    post, path = "/attachments/{id}/preview", tag = TAG, operation_id = "requestAttachmentPreview",
    params(("id" = Uuid, Path, description = "Attachment id")),
    responses((status = 200, body = Preview), (status = 404, body = Problem))
)]
async fn request_preview(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Preview>> {
    let file = store::readable(&state.db, &state.config.secret_key, user.viewer(), id).await?;
    Ok(Json(previews::request(&state, user.id, &file).await?))
}

/// The PDF of a preview that is `ready`, always as a download. It is made from
/// a file that anybody may have written: do not run scripts in it. Supports
/// `If-None-Match` and a single `Range`.
#[utoipa::path(
    get, path = "/attachments/{id}/preview/content", tag = TAG, operation_id = "getAttachmentPreviewContent",
    params(
        ("id" = Uuid, Path, description = "Attachment id"),
        ("If-None-Match" = Option<String>, Header, description = "ETag of a previous response"),
        ("Range" = Option<String>, Header, description = "One range, e.g. `bytes=0-1023`"),
        ("If-Range" = Option<String>, Header, description = "The ETag the range belongs to"),
    ),
    responses(
        (status = 200, body = Vec<u8>, content_type = "application/pdf", headers(("ETag" = String, description = "Strong validator"))),
        (status = 206, body = Vec<u8>, content_type = "application/pdf", description = "The range"),
        (status = 304, description = "Not modified"),
        (status = 404, body = Problem, description = "No such attachment; `preview_not_ready`: no converted preview (a PDF has none, see `content_url`)"),
        (status = 416, body = Problem, description = "The preview has no such bytes"),
    )
)]
async fn preview_content(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    method: Method,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let key = &state.config.secret_key;
    let file = store::readable(&state.db, key, user.viewer(), id).await?;
    let to = To::person(&state, &user);
    send_preview(&state, &file, &method, &headers, to).await
}

/// The converted preview of a file that they may read.
pub(super) async fn send_preview(
    state: &AppState,
    file: &Attachment,
    method: &Method,
    headers: &HeaderMap,
    to: To<'_>,
) -> ApiResult<Response> {
    let key = &state.config.secret_key;
    let preview = previews::of(state, file).await?;
    if preview.state != PreviewState::Ready || file.media_type == media::PDF {
        return Err(ApiError::NotFoundOf(
            "preview_not_ready",
            "there is no converted preview of this file".into(),
        ));
    }
    previews::touch(&state.db, file.content_id).await?;
    let content = Content {
        sha256: &preview.sha256,
        size: preview.size_bytes.unwrap_or_default().unsigned_abs(),
        media_type: media::PDF,
        disposition: name::disposition(false, &format!("{}.pdf", file.name)),
    };
    content.send(method, headers, to, |range, turns| {
        Body::from_stream(previews::stream(
            state.db.clone(),
            key.clone(),
            file.content_id,
            range,
            turns,
        ))
    })
}

fn value(text: &str) -> ApiResult<HeaderValue> {
    Ok(HeaderValue::from_str(text).map_err(anyhow::Error::from)?)
}

/// Delete an attachment: your own while nothing refers to it; as an
/// administrator of the project any that you can read, and those that nothing
/// refers to. Texts that refer to it stay as they are, old versions of pages
/// too.
#[utoipa::path(
    delete, path = "/attachments/{id}", tag = TAG, operation_id = "deleteAttachment",
    params(("id" = Uuid, Path, description = "Attachment id"), DeleteParams),
    responses(
        (status = 204),
        (status = 403, body = Problem),
        (status = 404, body = Problem),
        (status = 409, body = Problem, description = "`attachment_in_use`: a text refers to it; or the project is archived"),
    )
)]
async fn delete_attachment(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    QueryParams(params): QueryParams<DeleteParams>,
) -> ApiResult<StatusCode> {
    let file = store::known(&state.db, user.viewer(), id).await?;
    let project = file.project_id.to_string();
    let (mut tx, project) = access::begin(&state.db, &user, &project, ProjectRole::Member).await?;
    project.ensure_active()?;
    // Again, as what they may know of it can have changed, too.
    let file = store::known(&mut *tx, user.viewer(), id).await?;
    let in_use = store::lock(&mut tx, project.id, id).await?;
    let is_admin = project.role >= ProjectRole::Admin;
    if !is_admin && file.uploaded_by != Some(user.id) {
        return Err(ApiError::forbidden(
            "only the uploader or a project admin can delete this file",
        ));
    }
    if in_use && (!is_admin || file.only_unused || params.unused_only) {
        return Err(ApiError::ConflictOf(
            "attachment_in_use",
            "a text refers to this file; remove it there first".into(),
        ));
    }
    // What people do with the pages and files of their space is not for the log
    // that administrators read.
    if project.kind == ProjectKind::Team {
        audit::record(
            &mut *tx,
            audit::Entry {
                actor_id: Some(user.id),
                action: "attachment.delete",
                target_type: "attachment",
                target_id: id.to_string(),
                project_id: Some(project.id),
                // Never the name: it can be personal, and the log is permanent.
                data: json!({
                    "uploaded_by": file.uploaded_by,
                    "media_type": file.media_type,
                    "size_bytes": file.size_bytes,
                    "in_use": in_use,
                }),
            },
        )
        .await?;
    }
    // Last, because it locks the project's space counter.
    store::remove(&mut tx, id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Whether this is the content of a file or of its preview.
pub fn is_download(path: &str) -> bool {
    path.strip_prefix("/api/v1/attachments/")
        .and_then(|p| p.strip_suffix("/content"))
        .map(|p| p.strip_suffix("/preview").unwrap_or(p))
        .is_some_and(|id| !id.contains('/'))
}

/// Uploads get the long upload timeout.
pub fn is_upload(method: &Method, path: &str) -> bool {
    method == Method::POST
        && path
            .strip_prefix("/api/v1/projects/")
            .and_then(|p| p.strip_suffix("/attachments"))
            .is_some_and(|project| !project.contains('/'))
}

pub fn router() -> OpenApiRouter<AppState> {
    // A file is passed on as it arrives; its handler has the limit for its size.
    let uploads = OpenApiRouter::new()
        .routes(routes!(upload_attachment))
        .layer(DefaultBodyLimit::disable())
        .layer(axum::middleware::from_fn(bodies::streamed));
    OpenApiRouter::new()
        .merge(uploads)
        .routes(routes!(attachment_usage))
        .routes(routes!(unused_attachments))
        .routes(routes!(get_attachment, delete_attachment))
        .routes(routes!(attachment_content))
        .routes(routes!(get_preview, request_preview))
        .routes(routes!(preview_content))
}

#[cfg(test)]
mod tests {
    use futures_util::stream;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn an_upload_that_pauses_too_long_ends() {
        let quick = stream::iter([Ok::<_, std::io::Error>(Bytes::from_static(b"x"))]);
        let mut body = Box::pin(quick.chain(stream::pending()));
        assert_eq!(next_piece(&mut body).await.unwrap().unwrap(), "x");
        let started = tokio::time::Instant::now();
        let error = next_piece(&mut body).await.unwrap_err();
        assert_eq!(error.to_string(), "the upload stopped for 30 seconds");
        assert_eq!(started.elapsed().as_secs(), 30);
    }

    #[test]
    fn the_content_of_files_and_previews_has_places_of_its_own() {
        for (path, expected) in [
            ("1/content", true),
            ("1/preview/content", true),
            ("1/preview", false),
            ("1", false),
            ("1/other/content", false),
        ] {
            let path = format!("/api/v1/attachments/{path}");
            assert_eq!(is_download(&path), expected, "{path}");
        }
    }

    #[test]
    fn only_uploads_get_the_long_timeout() {
        let post = |path| is_upload(&Method::POST, path);
        assert!(post("/api/v1/projects/OXI/attachments"));
        assert!(!post("/api/v1/projects/OXI/issues/attachments"));
        assert!(!post("/api/v1/projects/OXI"));
        assert!(!is_upload(&Method::GET, "/api/v1/projects/OXI/attachments"));
    }
}
