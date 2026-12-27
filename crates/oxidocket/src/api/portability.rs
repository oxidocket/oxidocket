// SPDX-License-Identifier: MPL-2.0

//! Data portability: export projects or the whole instance, and import
//! OxiDocket archives or Jira exports (dry run first, then apply as a job).
//! See `docs/data-ownership.md` for the user story and
//! `docs/export-format.md` for the archive format.

use std::{io::Read, pin::Pin};

use axum::{
    Json,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, FromRequest, Multipart, Path, Request, State},
    http::{HeaderValue, Method, StatusCode, header},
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
    api::body::{JsonBody, QueryParams},
    audit,
    auth::{
        AdminAccount, AuthUser,
        authz::{self, ProjectRole},
    },
    chunks::Chunker,
    coord::jobs,
    error::{ApiError, ApiResult, Problem},
    portability::{
        EXPORT_JOB, IMPORT_JOB, LIMITS,
        analysis::{Analysis, Analyzer},
        apply::ImportJob,
        codec,
        export::{self, ExportJob},
        format::{FormatError, Includes, Scope, ScopeKind},
        jira, limits_for,
        plan::{self, ImportOptions, Plan, Upload},
        staged,
        store::{self, ChannelReader, NewArchive, StoredArchive},
    },
    spaces,
    state::AppState,
    work::access,
};

const TAG: &str = "portability";
/// Uploads and exports belong to the administrator who made them.
const NEEDS_ACCOUNT: &str =
    "Not an administrator, or the master admin API key (this needs a user account)";

/// An export or import job was queued.
#[derive(Debug, Serialize, ToSchema)]
pub struct JobStarted {
    pub job_id: Uuid,
    /// Poll this for `status`, `progress` and `result`.
    pub status_url: String,
    /// Exports: where the archive can be downloaded once the job succeeded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_url: Option<String>,
}

fn started(job_id: Uuid, download: bool) -> (StatusCode, Json<JobStarted>) {
    (
        StatusCode::ACCEPTED,
        Json(JobStarted {
            job_id,
            status_url: format!("/api/v1/jobs/{job_id}"),
            download_url: download.then(|| export::download_url(job_id)),
        }),
    )
}

async fn queue_export(state: &AppState, user: &AuthUser, req: ExportJob) -> ApiResult<Uuid> {
    let mut tx = state.db.begin().await?;
    let payload = serde_json::to_value(&req).map_err(anyhow::Error::from)?;
    let job_id = jobs::enqueue(&mut *tx, EXPORT_JOB, payload, Some(user.id)).await?;
    audit::record(
        &mut *tx,
        audit::Entry {
            actor_id: Some(user.id),
            action: "export.request",
            target_type: "export",
            target_id: job_id.to_string(),
            project_id: match req.project_ids[..] {
                [project] => Some(project),
                _ => req.space_id,
            },
            data: json!({
                "scope": req.scope.as_str(),
                "project_ids": req.project_ids,
                "include_emails": req.include_emails,
                "include_password_hashes": req.include_password_hashes,
            }),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(job_id)
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
struct ProjectExportParams {
    /// Add user emails as matching hints for the importer (instance
    /// administrators only; emails are private).
    #[serde(default)]
    include_emails: bool,
}

/// Projects the caller administers, or 404/403 like `access::project`.
async fn administered(state: &AppState, user: &AuthUser, keys: &[String]) -> ApiResult<Vec<Uuid>> {
    let mut ids = Vec::new();
    for key in keys {
        let p = access::project(&state.db, user, key, ProjectRole::Admin).await?;
        if !ids.contains(&p.id) {
            ids.push(p.id);
        }
    }
    Ok(ids)
}

fn emails_allowed(user: &AuthUser, wanted: bool) -> ApiResult<bool> {
    if wanted && !user.is_admin {
        return Err(ApiError::forbidden(
            "only instance administrators can export emails",
        ));
    }
    Ok(wanted)
}

/// Export a project (project admins). Runs as a background job: poll the
/// job, then download the archive from `download_url`.
#[utoipa::path(
    post, path = "/projects/{key}/export", tag = TAG, operation_id = "exportProject",
    params(("key" = String, Path, description = "Project key or id"), ProjectExportParams),
    responses((status = 202, body = JobStarted), (status = 403, body = Problem), (status = 404, body = Problem))
)]
async fn export_project(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
    QueryParams(params): QueryParams<ProjectExportParams>,
) -> ApiResult<(StatusCode, Json<JobStarted>)> {
    let project_ids = administered(&state, &user, &[key]).await?;
    let req = ExportJob {
        scope: ScopeKind::Project,
        project_ids,
        space_id: None,
        include_emails: emails_allowed(&user, params.include_emails)?,
        include_password_hashes: false,
    };
    Ok(started(queue_export(&state, &user, req).await?, true))
}

/// Several projects to export together.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectsExport {
    /// Project keys (or ids); you must administer each one. Links between
    /// these projects are kept.
    pub projects: Vec<String>,
    /// Add user emails as matching hints (instance administrators only).
    #[serde(default)]
    pub include_emails: bool,
}

/// Export several projects together, keeping the links between them.
#[utoipa::path(
    post, path = "/projects/export", tag = TAG, operation_id = "exportProjects",
    request_body = ProjectsExport,
    responses((status = 202, body = JobStarted), (status = 403, body = Problem), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn export_projects(
    State(state): State<AppState>,
    user: AuthUser,
    JsonBody(body): JsonBody<ProjectsExport>,
) -> ApiResult<(StatusCode, Json<JobStarted>)> {
    if body.projects.is_empty() || body.projects.len() > 100 {
        return Err(ApiError::invalid("projects", "list 1 to 100 projects"));
    }
    let project_ids = administered(&state, &user, &body.projects).await?;
    let req = ExportJob {
        scope: ScopeKind::Project,
        project_ids,
        space_id: None,
        include_emails: emails_allowed(&user, body.include_emails)?,
        include_password_hashes: false,
    };
    Ok(started(queue_export(&state, &user, req).await?, true))
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
struct InstanceExportParams {
    /// Include password hashes so local accounts can sign on after a
    /// restore. Sensitive: off by default, recorded in the audit log.
    #[serde(default)]
    include_password_hashes: bool,
}

/// Export the whole instance (administrators): every user, project, issue,
/// the instance settings and single sign-on providers (without secrets).
#[utoipa::path(
    post, path = "/admin/export", tag = TAG, operation_id = "exportInstance",
    params(InstanceExportParams),
    responses((status = 202, body = JobStarted), (status = 403, body = Problem, description = NEEDS_ACCOUNT)),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn export_instance(
    State(state): State<AppState>,
    admin: AdminAccount,
    QueryParams(params): QueryParams<InstanceExportParams>,
) -> ApiResult<(StatusCode, Json<JobStarted>)> {
    let req = ExportJob {
        scope: ScopeKind::Instance,
        project_ids: Vec::new(),
        space_id: None,
        include_emails: true,
        include_password_hashes: params.include_password_hashes,
    };
    Ok(started(queue_export(&state, &admin, req).await?, true))
}

/// Export your own personal space: its pages with their versions and trash, its
/// files, and whom it is shared with. Also while spaces are switched off. The
/// archive is not sealed: whoever has it, or imports it for you, can read
/// everything in it.
#[utoipa::path(
    post, path = "/me/space/export", tag = TAG, operation_id = "exportMySpace",
    responses((status = 202, body = JobStarted), (status = 401, body = Problem), (status = 403, body = Problem, description = "The token does not include personal spaces"), (status = 404, body = Problem))
)]
async fn export_my_space(
    State(state): State<AppState>,
    user: AuthUser,
) -> ApiResult<(StatusCode, Json<JobStarted>)> {
    let mut conn = state.db.acquire().await?;
    spaces::store::ensure_reach(user.viewer())?;
    let space_id = spaces::store::own_id(&mut conn, user.viewer()).await?;
    drop(conn);
    let req = ExportJob {
        scope: ScopeKind::Space,
        project_ids: Vec::new(),
        space_id: Some(space_id),
        include_emails: false,
        include_password_hashes: false,
    };
    Ok(started(queue_export(&state, &user, req).await?, true))
}

/// Download a finished export. Only its requester may download it, while
/// they still have the access exporting needed, until it expires.
#[utoipa::path(
    get, path = "/exports/{id}/download", tag = TAG, operation_id = "downloadExport",
    params(("id" = Uuid, Path, description = "Export job id")),
    responses(
        (status = 200, description = "The archive (`application/zstd`, a `.tar.zst`)", content_type = "application/zstd"),
        (status = 404, body = Problem), (status = 409, body = Problem)
    )
)]
async fn download_export(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    let Some(stored) = store::get(&state.db, id).await?.filter(|a| {
        a.kind == "export" && a.created_by == user.id && a.expires_at > chrono::Utc::now()
    }) else {
        let job = jobs::get(&state.db, id).await?;
        let job = job.and_then(|j| j.for_viewer(&state.config.secret_key, Some(user.viewer())));
        let pending = job.is_some_and(|j| {
            j.kind == EXPORT_JOB
                && j.created_by == Some(user.id)
                && matches!(j.status.as_str(), "queued" | "running")
        });
        return Err(if pending {
            ApiError::conflict("the export is not ready yet; poll its job")
        } else {
            ApiError::not_found("export")
        });
    };
    let scope = stored.scope_kind();
    match scope {
        ScopeKind::Project => {
            for project in &stored.project_ids {
                authz::require_project_role(&state.db, &user, *project, ProjectRole::Admin).await?;
            }
        }
        // Also while spaces are switched off, but not once it is another's.
        ScopeKind::Space => {
            let mut conn = state.db.acquire().await?;
            let own = spaces::store::own_id(&mut conn, user.viewer()).await.ok();
            if own.is_none() || own != stored.project_ids.first().copied() {
                return Err(ApiError::not_found("export"));
            }
        }
        ScopeKind::Instance => {
            if !user.is_admin {
                return Err(ApiError::not_found("export"));
            }
            if !user.has_scope("admin") {
                return Err(ApiError::forbidden("this token lacks the admin scope"));
            }
        }
    }
    let room = state.answers.stream(user.id).await?;
    audit::record(
        &state.db,
        audit::Entry {
            actor_id: Some(user.id),
            action: "export.download",
            target_type: "export",
            target_id: id.to_string(),
            project_id: (stored.project_ids.len() == 1).then(|| stored.project_ids[0]),
            data: json!({ "scope": scope.as_str(), "bytes": stored.size_bytes, "sha256": stored.sha256 }),
        },
    )
    .await?;
    let mut res = Response::new(Body::from_stream(store::stream(
        state.db.clone(),
        state.config.secret_key.clone(),
        id,
    )));
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zstd"),
    );
    // Already compressed: keep the compression layer from re-encoding it.
    h.insert(
        header::CONTENT_ENCODING,
        HeaderValue::from_static("identity"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(stored.size_bytes));
    h.insert(
        "x-content-sha256",
        HeaderValue::from_str(&stored.sha256).map_err(anyhow::Error::from)?,
    );
    // The filename is generated by us (key and timestamp), never user input.
    h.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!("attachment; filename=\"{}\"", stored.filename))
            .map_err(anyhow::Error::from)?,
    );
    Ok(room.keep(res))
}

// ------------------------------------------------------------------ imports

/// Upload failures: either an API error or a body over the limit (413).
pub enum UploadError {
    Api(ApiError),
    TooLarge(u64),
}

impl From<ApiError> for UploadError {
    fn from(e: ApiError) -> Self {
        Self::Api(e)
    }
}

impl From<sqlx::Error> for UploadError {
    fn from(e: sqlx::Error) -> Self {
        Self::Api(e.into())
    }
}

impl From<FormatError> for UploadError {
    fn from(e: FormatError) -> Self {
        Self::Api(e.into())
    }
}

impl IntoResponse for UploadError {
    fn into_response(self) -> Response {
        match self {
            Self::Api(e) => e.into_response(),
            Self::TooLarge(limit) => ApiError::TooLarge(format!(
                "the upload is larger than the {limit}-byte limit for this kind of import"
            ))
            .into_response(),
        }
    }
}

type ByteStream<'a> = Pin<Box<dyn Stream<Item = Result<Bytes, UploadError>> + Send + 'a>>;

fn multipart_error(limit: u64) -> impl Fn(axum::extract::multipart::MultipartError) -> UploadError {
    move |e| {
        if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            UploadError::TooLarge(limit)
        } else {
            UploadError::Api(ApiError::bad_request(format!(
                "invalid multipart body: {}",
                e.body_text()
            )))
        }
    }
}

/// Enforce `limit` on a byte stream.
fn limited(stream: ByteStream<'_>, limit: u64) -> ByteStream<'_> {
    let mut total = 0u64;
    Box::pin(stream.map(move |chunk| {
        let chunk = chunk?;
        total += chunk.len() as u64;
        if total > limit {
            return Err(UploadError::TooLarge(limit));
        }
        Ok(chunk)
    }))
}

/// Run `f` with the uploaded file as a byte stream: the first file field of
/// a `multipart/form-data` body, or the raw body otherwise.
async fn with_upload<T>(
    state: &AppState,
    req: Request,
    limit: u64,
    f: impl AsyncFnOnce(ByteStream<'_>) -> Result<T, UploadError>,
) -> Result<T, UploadError> {
    let multipart = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("multipart/form-data"));
    if !multipart {
        let body: ByteStream<'_> = Box::pin(req.into_body().into_data_stream().map(|c| {
            c.map_err(|e| {
                UploadError::Api(ApiError::bad_request(format!("the upload failed: {e}")))
            })
        }));
        return f(limited(body, limit)).await;
    }
    let mut form = Multipart::from_request(req, state)
        .await
        .map_err(|e| UploadError::Api(ApiError::bad_request(e.body_text())))?;
    while let Some(field) = form.next_field().await.map_err(multipart_error(limit))? {
        if field.file_name().is_none() && !matches!(field.name(), Some("file" | "archive")) {
            continue;
        }
        let body: ByteStream<'_> = Box::pin(field.map(|c| c.map_err(multipart_error(limit))));
        return f(limited(body, limit)).await;
    }
    Err(ApiError::invalid("file", "is required (a multipart file field)").into())
}

/// Read a whole (small) upload into memory, up to `limit` bytes.
pub async fn read_upload(
    state: &AppState,
    req: Request,
    limit: u64,
) -> Result<Vec<u8>, UploadError> {
    with_upload(state, req, limit, async |mut body: ByteStream<'_>| {
        let mut buf = Vec::new();
        while let Some(chunk) = body.next().await {
            buf.extend_from_slice(&chunk?);
        }
        if buf.is_empty() {
            return Err(ApiError::invalid("file", "is required").into());
        }
        Ok(buf)
    })
    .await
}

/// Hashes everything the analyzer reads (the whole upload).
struct Hashing<R> {
    inner: R,
    hash: Sha256,
}

impl<R: Read> Read for Hashing<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hash.update(&buf[..n]);
        Ok(n)
    }
}

/// Stream an upload into the chunk table while the analyzer reads it on a
/// blocking thread. Nothing is kept if the archive is refused.
async fn store_upload(
    state: &AppState,
    user: &AuthUser,
    mut body: ByteStream<'_>,
    scope: ScopeKind,
    source: &str,
) -> Result<(StoredArchive, Analysis), UploadError> {
    let id = Uuid::now_v7();
    let mut tx = state.db.begin().await?;
    store::create(
        &mut tx,
        NewArchive {
            id,
            kind: "upload",
            scope,
            source,
            project_ids: Vec::new(),
            created_by: user.id,
            filename: format!("import-{}.tar.zst", scope.as_str()),
        },
    )
    .await?;
    let limits = limits_for(source);
    let (feed, rx) = tokio::sync::mpsc::channel::<Bytes>(8);
    let key = state.config.secret_key.clone();
    let analyzer = tokio::task::spawn_blocking(move || {
        let mut source = Hashing {
            inner: ChannelReader::new(rx),
            hash: Sha256::new(),
        };
        let mut visitor = Analyzer::new(scope, &key);
        codec::read(&mut source, &limits, &mut visitor)?;
        // Anything after the archive still counts towards the hash.
        std::io::copy(&mut source, &mut std::io::sink())
            .map_err(|e| FormatError::new(e.to_string()))?;
        Ok::<_, FormatError>((visitor.finish()?, hex::encode(source.hash.finalize())))
    });
    let mut chunker = Chunker::default();
    let mut received = 0u64;
    let mut all_sent = true;
    while let Some(chunk) = body.next().await {
        let chunk = chunk?;
        received += chunk.len() as u64;
        let mut data = chunk.clone();
        while chunker.fill(&mut data) {
            let (seq, full) = chunker.chunk();
            store::put_chunk(&mut tx, &state.config.secret_key, id, seq, full).await?;
            chunker.next();
        }
        if feed.send(chunk).await.is_err() {
            // The analyzer stopped early: its error explains why.
            all_sent = false;
            break;
        }
    }
    drop(feed);
    let (analysis, sha) = analyzer.await.map_err(|e| ApiError::Internal(e.into()))??;
    ensure_reach(user, &analysis)?;
    if !all_sent {
        return Err(ApiError::invalid("archive", "the archive ended unexpectedly").into());
    }
    if received == 0 {
        return Err(ApiError::invalid("file", "is required").into());
    }
    let (seq, last) = chunker.chunk();
    if !last.is_empty() {
        store::put_chunk(&mut tx, &state.config.secret_key, id, seq, last).await?;
    }
    let mut stored = store::complete(&mut tx, id, received, &sha).await?;
    let value = staged::storable(&analysis, &state.config.secret_key, id)?;
    sqlx::query("UPDATE portability_archives SET analysis = $2 WHERE id = $1")
        .bind(id)
        .bind(&value)
        .execute(&mut *tx)
        .await?;
    stored.analysis = Some(value);
    audit::record(
        &mut *tx,
        audit::Entry {
            actor_id: Some(user.id),
            action: "import.upload",
            target_type: "import",
            target_id: id.to_string(),
            project_id: None,
            // (What it is of, not where it was sent: one of a space comes with projects.)
            data: json!({ "scope": analysis.manifest.scope.kind.as_str(), "source": source, "bytes": received, "sha256": sha }),
        },
    )
    .await?;
    tx.commit().await?;
    Ok((stored, analysis))
}

async fn plan_for(
    state: &AppState,
    user: &AuthUser,
    stored: &StoredArchive,
    analysis: &Analysis,
    options: &ImportOptions,
) -> ApiResult<Plan> {
    let mut conn = state.db.acquire().await?;
    let (plan, _) = plan::build(
        &mut conn,
        &state.config.secret_key,
        Upload::of(stored, &state.config.secret_key),
        analysis,
        options,
    )
    .await?;
    // Only what is shown counts as seen.
    let plan = as_seen_by(user, plan);
    store::saw_risks(&mut *conn, stored.id, &plan.risks(&state.config.secret_key)).await?;
    Ok(plan)
}

/// What a token that does not include personal spaces is told of a plan.
fn as_seen_by(user: &AuthUser, plan: Plan) -> Plan {
    if spaces::admin::knows_spaces(Some(user.viewer())) {
        plan
    } else {
        plan.without_spaces()
    }
}

/// The archive of one personal space is only for those who may know of spaces.
fn ensure_reach(user: &AuthUser, analysis: &Analysis) -> ApiResult<()> {
    match analysis.manifest.scope.kind {
        ScopeKind::Space => spaces::store::ensure_reach(user.viewer()),
        ScopeKind::Project | ScopeKind::Instance => Ok(()),
    }
}

/// Upload an archive of `scope` and return its dry-run plan.
async fn upload_archive(
    state: &AppState,
    user: &AuthUser,
    req: Request,
    scope: ScopeKind,
) -> Result<(StatusCode, Json<Plan>), UploadError> {
    let (stored, analysis) = with_upload(state, req, LIMITS.max_upload_bytes, async |body| {
        store_upload(state, user, body, scope, "oxidocket").await
    })
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(plan_for(state, user, &stored, &analysis, &ImportOptions::default()).await?),
    ))
}

/// Upload a project archive (one or more projects; administrators, because
/// imports create accounts and keep original authors). Returns the dry-run
/// plan; nothing is imported until `POST /imports/{id}/apply`. Send the
/// `.tar.zst` as a multipart file field or as the raw body.
#[utoipa::path(
    post, path = "/projects/import", tag = TAG, operation_id = "uploadProjectImport",
    request_body(content = Vec<u8>, content_type = "multipart/form-data", description = "The archive, as a `file` field (or the raw body)"),
    responses((status = 201, body = Plan), (status = 403, body = Problem, description = NEEDS_ACCOUNT), (status = 413, body = Problem), (status = 422, body = Problem)),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn import_project(
    State(state): State<AppState>,
    admin: AdminAccount,
    req: Request,
) -> Result<(StatusCode, Json<Plan>), UploadError> {
    upload_archive(&state, &admin, req, ScopeKind::Project).await
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct JiraParams {
    /// How the export writes dates, as a strftime pattern (e.g.
    /// `%d.%m.%Y %H:%M`), when it is not one of the formats recognised
    /// automatically.
    pub date_format: Option<String>,
    /// The language of month names in dates: `en` (default), `de`, `fr`,
    /// `es`, `it`, `nl` or `pt`.
    pub locale: Option<String>,
}

/// Upload a Jira project export: the REST search response JSON (API v2,
/// `fields=*all&expand=names,changelog`) or Jira's CSV export. It is
/// converted and returns the same dry-run plan.
#[utoipa::path(
    post, path = "/projects/import/jira", tag = TAG, operation_id = "uploadJiraImport",
    params(JiraParams),
    request_body(content = Vec<u8>, content_type = "multipart/form-data", description = "The Jira export, as a `file` field (or the raw body)"),
    responses((status = 201, body = Plan), (status = 403, body = Problem, description = NEEDS_ACCOUNT), (status = 413, body = Problem), (status = 422, body = Problem)),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn import_jira(
    State(state): State<AppState>,
    admin: AdminAccount,
    QueryParams(params): QueryParams<JiraParams>,
    req: Request,
) -> Result<(StatusCode, Json<Plan>), UploadError> {
    let dates = jira::Dates::new(params.date_format.as_deref(), params.locale.as_deref())?;
    // Conversion holds the whole file in memory: one (or a few) at a time.
    let _permit = crate::portability::JIRA_CONVERSIONS
        .acquire()
        .await
        .map_err(|e| ApiError::Internal(e.into()))?;
    let bytes = read_upload(&state, req, LIMITS.max_jira_bytes).await?;
    let (archive, source, warnings) = crate::portability::blocking(move || {
        let converted = jira::convert(&bytes, &dates)?;
        let mut dataset = converted.dataset;
        let keys = dataset.projects.iter().map(|p| p.key.clone()).collect();
        let (archive, _) = codec::write_dataset(
            &mut dataset,
            Scope {
                kind: ScopeKind::Project,
                project_keys: keys,
            },
            Includes {
                emails: true,
                password_hashes: false,
            },
            chrono::Utc::now(),
        )
        .map_err(crate::portability::io_err)?;
        Ok((archive, converted.source, converted.warnings))
    })
    .await?;
    let body: ByteStream<'_> = Box::pin(futures_util::stream::once(async move {
        Ok(Bytes::from(archive))
    }));
    let (stored, mut analysis) =
        store_upload(&state, &admin, body, ScopeKind::Project, source).await?;
    analysis.warnings.splice(0..0, warnings);
    let value = staged::storable(&analysis, &state.config.secret_key, stored.id)?;
    sqlx::query("UPDATE portability_archives SET analysis = $2 WHERE id = $1")
        .bind(stored.id)
        .bind(value)
        .execute(&state.db)
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(
            plan_for(
                &state,
                &admin,
                &stored,
                &analysis,
                &ImportOptions::default(),
            )
            .await?,
        ),
    ))
}

/// Upload a full-instance archive (administrators). Returns the dry-run plan.
#[utoipa::path(
    post, path = "/admin/import", tag = TAG, operation_id = "uploadInstanceImport",
    request_body(content = Vec<u8>, content_type = "multipart/form-data", description = "The archive, as a `file` field (or the raw body)"),
    responses((status = 201, body = Plan), (status = 403, body = Problem, description = NEEDS_ACCOUNT), (status = 413, body = Problem), (status = 422, body = Problem)),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn import_instance(
    State(state): State<AppState>,
    admin: AdminAccount,
    req: Request,
) -> Result<(StatusCode, Json<Plan>), UploadError> {
    upload_archive(&state, &admin, req, ScopeKind::Instance).await
}

/// An upload of the caller (an administrator) with its analysis, or 404.
async fn own_upload(
    state: &AppState,
    admin: &AdminAccount,
    id: Uuid,
) -> ApiResult<(StoredArchive, Analysis)> {
    let stored = store::get(&state.db, id)
        .await?
        .filter(|a| a.kind == "upload" && a.created_by == admin.id)
        .ok_or_else(|| ApiError::not_found("import"))?;
    let analysis = staged::stored_analysis(&stored, &state.config.secret_key)?
        .ok_or_else(|| ApiError::not_found("import"))?;
    ensure_reach(admin, &analysis)?;
    Ok((stored, analysis))
}

/// Get an import's plan (as uploaded, without options), with the last
/// failed apply if any.
#[utoipa::path(
    get, path = "/imports/{id}", tag = TAG, operation_id = "getImport",
    params(("id" = Uuid, Path, description = "Import id")),
    responses((status = 200, body = Plan), (status = 403, body = Problem, description = NEEDS_ACCOUNT), (status = 404, body = Problem)),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn get_import(
    State(state): State<AppState>,
    admin: AdminAccount,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Plan>> {
    let (stored, analysis) = own_upload(&state, &admin, id).await?;
    Ok(Json(
        plan_for(
            &state,
            &admin,
            &stored,
            &analysis,
            &ImportOptions::default(),
        )
        .await?,
    ))
}

/// Dry run with options (new project keys, user mapping): see what applying
/// them would do. Writes nothing.
#[utoipa::path(
    post, path = "/imports/{id}/plan", tag = TAG, operation_id = "planImport",
    params(("id" = Uuid, Path, description = "Import id")),
    request_body = ImportOptions,
    responses((status = 200, body = Plan), (status = 403, body = Problem, description = NEEDS_ACCOUNT), (status = 404, body = Problem), (status = 422, body = Problem)),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn plan_import(
    State(state): State<AppState>,
    admin: AdminAccount,
    Path(id): Path<Uuid>,
    JsonBody(options): JsonBody<ImportOptions>,
) -> ApiResult<Json<Plan>> {
    let (stored, analysis) = own_upload(&state, &admin, id).await?;
    Ok(Json(
        plan_for(&state, &admin, &stored, &analysis, &options).await?,
    ))
}

/// Apply an import with options. It runs as a job in one transaction: all of
/// it is imported, or nothing. Refused (422) while the plan has errors, and
/// (409) if it is not the reviewed one any more: send its `fingerprint`.
/// Retrying after a failed apply is allowed.
#[utoipa::path(
    post, path = "/imports/{id}/apply", tag = TAG, operation_id = "applyImport",
    params(("id" = Uuid, Path, description = "Import id")),
    request_body = ImportOptions,
    responses((status = 202, body = JobStarted), (status = 403, body = Problem, description = NEEDS_ACCOUNT), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn apply_import(
    State(state): State<AppState>,
    admin: AdminAccount,
    Path(id): Path<Uuid>,
    JsonBody(mut options): JsonBody<ImportOptions>,
) -> ApiResult<(StatusCode, Json<JobStarted>)> {
    let (_, analysis) = own_upload(&state, &admin, id).await?;
    let mut tx = state.db.begin().await?;
    let stored = store::lock(&mut tx, id)
        .await?
        .ok_or_else(|| ApiError::not_found("import"))?;
    if stored.applied_at.is_some() {
        return Err(ApiError::conflict("this import was already applied"));
    }
    if let Some(job) = stored.apply_job_id
        && jobs::get(&mut *tx, job)
            .await?
            .is_some_and(|j| matches!(j.status.as_str(), "queued" | "running"))
    {
        return Err(ApiError::conflict("this import is already being applied"));
    }
    let (plan, _) = plan::build(
        &mut tx,
        &state.config.secret_key,
        Upload::of(&stored, &state.config.secret_key),
        &analysis,
        &options,
    )
    .await?;
    let plan = as_seen_by(&admin, plan);
    if let Some(failure) = plan
        .last_failure
        .as_ref()
        .filter(|_| !plan.ready && plan.errors.is_empty())
    {
        return Err(ApiError::conflict(format!(
            "this plan already failed: {}; change the options or fix the cause, then apply again (or pass \"retry\": true)",
            failure.message
        )));
    }
    if !plan.errors.is_empty() {
        return Err(ApiError::Validation(
            [(
                "plan".to_owned(),
                plan.errors.into_iter().map(|f| f.message).collect(),
            )]
            .into(),
        ));
    }
    if let Some(reviewed) = &options.fingerprint {
        plan.check_reviewed(reviewed)?;
    } else if (plan.risks(&state.config.secret_key).iter())
        .any(|risk| !stored.seen_risks.contains(risk))
    {
        return Err(ApiError::conflict(
            "There are new warnings since you looked. Review the import again.",
        ));
    }
    // The settings can change until the job has its turn: it checks again.
    options.fingerprint = Some(plan.fingerprint.clone());
    let payload = serde_json::to_value(ImportJob {
        fingerprint: Some(plan.fingerprint.clone()),
        import_id: id,
        options,
    })
    .map_err(anyhow::Error::from)?;
    let job_id = jobs::enqueue(&mut *tx, IMPORT_JOB, payload, Some(admin.id)).await?;
    sqlx::query("UPDATE portability_archives SET apply_job_id = $2, failure = NULL WHERE id = $1")
        .bind(id)
        .bind(job_id)
        .execute(&mut *tx)
        .await?;
    audit::record(
        &mut *tx,
        audit::Entry {
            actor_id: Some(admin.id),
            action: "import.start",
            target_type: "import",
            target_id: id.to_string(),
            project_id: None,
            data: json!({ "job_id": job_id }),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(started(job_id, false))
}

/// Discard an upload that will not be applied.
#[utoipa::path(
    delete, path = "/imports/{id}", tag = TAG, operation_id = "deleteImport",
    params(("id" = Uuid, Path, description = "Import id")),
    responses((status = 204), (status = 403, body = Problem, description = NEEDS_ACCOUNT), (status = 404, body = Problem)),
    extensions(("x-oxidocket-admin" = json!(true))),
)]
async fn delete_import(
    State(state): State<AppState>,
    admin: AdminAccount,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    store::get(&state.db, id)
        .await?
        .filter(|a| a.kind == "upload" && a.created_by == admin.id)
        .ok_or_else(|| ApiError::not_found("import"))?;
    let mut tx = state.db.begin().await?;
    store::delete(&mut *tx, id).await?;
    audit::record(
        &mut *tx,
        audit::Entry {
            actor_id: Some(admin.id),
            action: "import.delete",
            target_type: "import",
            target_id: id.to_string(),
            project_id: None,
            data: json!({}),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Upload endpoints: they get the long upload timeout.
pub fn is_upload(method: &Method, path: &str) -> bool {
    method == Method::POST
        && matches!(
            path,
            "/api/v1/projects/import" | "/api/v1/projects/import/jira" | "/api/v1/admin/import"
        )
}

pub fn router() -> OpenApiRouter<AppState> {
    // Uploads stream past the global body limit, and are not held in memory;
    // `with_upload` enforces each endpoint's own limit while streaming.
    let uploads = OpenApiRouter::new()
        .routes(routes!(import_project))
        .routes(routes!(import_jira))
        .routes(routes!(import_instance))
        .layer(DefaultBodyLimit::disable())
        .layer(axum::middleware::from_fn(crate::bodies::streamed));
    OpenApiRouter::new()
        .routes(routes!(export_project))
        .routes(routes!(export_projects))
        .routes(routes!(export_instance))
        .routes(routes!(export_my_space))
        .routes(routes!(download_export))
        .routes(routes!(get_import, delete_import))
        .routes(routes!(plan_import))
        .routes(routes!(apply_import))
        .merge(uploads)
}
