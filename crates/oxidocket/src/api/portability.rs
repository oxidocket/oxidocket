//! Data portability: export projects or the whole instance, and import
//! OxiDocket archives or Jira exports (dry run first, then apply as a job).
//! See `docs/data-ownership.md` for the user story and
//! `docs/export-format.md` for the archive format.

use axum::{
    Json,
    body::Body,
    extract::{DefaultBodyLimit, FromRequest, Multipart, Path, Request, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    api::body::{JsonBody, QueryParams},
    audit,
    auth::{
        AdminUser, AuthUser,
        authz::{self, ProjectRole},
    },
    coord::jobs,
    error::{ApiError, ApiResult, Problem},
    portability::{
        EXPORT_JOB, IMPORT_JOB, LIMITS,
        apply::{self, ImportJob},
        archive::{self, Archive},
        export::{self, ExportJob},
        format::{Includes, Scope, ScopeKind},
        jira,
        plan::{self, ImportOptions, Plan},
        store::{self, NewArchive, StoredArchive},
    },
    state::AppState,
    work::access,
};

const TAG: &str = "portability";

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

async fn queue_export(
    state: &AppState,
    user: &AuthUser,
    req: ExportJob,
    project_id: Option<Uuid>,
) -> ApiResult<Uuid> {
    let mut tx = state.db.begin().await?;
    let job_id = jobs::enqueue(
        &mut *tx,
        EXPORT_JOB,
        serde_json::to_value(&req).map_err(anyhow::Error::from)?,
        Some(user.id),
    )
    .await?;
    audit::record(
        &mut *tx,
        audit::Entry {
            actor_id: Some(user.id),
            action: "export.request",
            target_type: "export",
            target_id: job_id.to_string(),
            project_id,
            data: json!({
                "scope": req.scope.as_str(),
                "include_emails": req.include_emails,
                "include_password_hashes": req.include_password_hashes,
            }),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(job_id)
}

/// Export a project (project admins). Runs as a background job: poll the
/// job, then download the archive from `download_url`.
#[utoipa::path(
    post, path = "/projects/{key}/export", tag = TAG, operation_id = "exportProject",
    params(("key" = String, Path, description = "Project key or id")),
    responses((status = 202, body = JobStarted), (status = 403, body = Problem), (status = 404, body = Problem))
)]
async fn export_project(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key): Path<String>,
) -> ApiResult<(StatusCode, Json<JobStarted>)> {
    let p = access::project(&state.db, &user, &key, ProjectRole::Admin).await?;
    let req = ExportJob {
        scope: ScopeKind::Project,
        project_id: Some(p.id),
        // Emails are private to administrators (see `User::visible_to`).
        include_emails: user.is_admin,
        include_password_hashes: false,
    };
    let job_id = queue_export(&state, &user, req, Some(p.id)).await?;
    Ok(started(job_id, true))
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
struct InstanceExportParams {
    /// Include password hashes so local accounts can sign in after a
    /// restore. Sensitive: off by default, recorded in the audit log.
    #[serde(default)]
    include_password_hashes: bool,
}

/// Export the whole instance (administrators): every user, project and
/// issue. Runs as a background job.
#[utoipa::path(
    post, path = "/admin/export", tag = TAG, operation_id = "exportInstance",
    params(InstanceExportParams),
    responses((status = 202, body = JobStarted), (status = 403, body = Problem))
)]
async fn export_instance(
    State(state): State<AppState>,
    admin: AdminUser,
    QueryParams(params): QueryParams<InstanceExportParams>,
) -> ApiResult<(StatusCode, Json<JobStarted>)> {
    let req = ExportJob {
        scope: ScopeKind::Instance,
        project_id: None,
        include_emails: true,
        include_password_hashes: params.include_password_hashes,
    };
    let job_id = queue_export(&state, &admin, req, None).await?;
    Ok(started(job_id, true))
}

/// Download a finished export. Only its requester may download it, while
/// they still have access to what it contains, until it expires.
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
        let pending = jobs::get(&state.db, id).await?.is_some_and(|j| {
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
    // Downloading needs what exporting needed: project admin, or for
    // instance archives an admin (and, for tokens, the admin scope).
    if let Some(project) = stored.project_id {
        authz::require_project_role(&state.db, &user, project, ProjectRole::Admin).await?;
    } else if !user.is_admin {
        return Err(ApiError::not_found("export"));
    } else if !user.has_scope("admin") {
        return Err(ApiError::forbidden("this token lacks the admin scope"));
    }
    audit::record(
        &state.db,
        audit::Entry {
            actor_id: Some(user.id),
            action: "export.download",
            target_type: "export",
            target_id: id.to_string(),
            project_id: stored.project_id,
            data: json!({ "bytes": stored.size_bytes, "sha256": stored.sha256 }),
        },
    )
    .await?;
    let body = Body::from_stream(store::stream(state.db.clone(), id));
    let mut res = Response::new(body);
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
    Ok(res)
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

impl From<crate::portability::format::FormatError> for UploadError {
    fn from(e: crate::portability::format::FormatError) -> Self {
        Self::Api(e.into())
    }
}

impl IntoResponse for UploadError {
    fn into_response(self) -> Response {
        match self {
            Self::Api(e) => e.into_response(),
            Self::TooLarge(limit) => {
                let mut res = (
                    StatusCode::PAYLOAD_TOO_LARGE,
                    Json(Problem {
                        kind: "payload_too_large".into(),
                        title: "Payload Too Large".into(),
                        status: 413,
                        detail: Some(format!(
                            "the upload is larger than the {limit}-byte limit (OXIDOCKET_IMPORT_MAX_BYTES)"
                        )),
                        errors: None,
                    }),
                )
                    .into_response();
                res.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/problem+json"),
                );
                res
            }
        }
    }
}

/// Append a chunk, enforcing the limit.
fn push(buf: &mut Vec<u8>, chunk: &[u8], limit: u64) -> Result<(), UploadError> {
    if (buf.len() + chunk.len()) as u64 > limit {
        return Err(UploadError::TooLarge(limit));
    }
    buf.extend_from_slice(chunk);
    Ok(())
}

/// Read the uploaded file: the first file field of a `multipart/form-data`
/// body, or the raw body otherwise. Streams and stops at `limit` bytes.
pub async fn read_upload(
    state: &AppState,
    req: Request,
    limit: u64,
) -> Result<Vec<u8>, UploadError> {
    let multipart = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("multipart/form-data"));
    let mut buf = Vec::new();
    if multipart {
        let bad = |e: axum::extract::multipart::MultipartError| {
            if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
                UploadError::TooLarge(limit)
            } else {
                UploadError::Api(ApiError::bad_request(format!(
                    "invalid multipart body: {}",
                    e.body_text()
                )))
            }
        };
        let mut form = Multipart::from_request(req, state)
            .await
            .map_err(|e| UploadError::Api(ApiError::bad_request(e.body_text())))?;
        while let Some(mut field) = form.next_field().await.map_err(bad)? {
            if field.file_name().is_none() && !matches!(field.name(), Some("file" | "archive")) {
                continue;
            }
            while let Some(chunk) = field.chunk().await.map_err(bad)? {
                push(&mut buf, &chunk, limit)?;
            }
            return Ok(buf);
        }
        return Err(ApiError::invalid("file", "is required (a multipart file field)").into());
    }
    let mut stream = req.into_body().into_data_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| ApiError::bad_request(format!("the upload failed: {e}")))?;
        push(&mut buf, &chunk, limit)?;
    }
    if buf.is_empty() {
        return Err(ApiError::invalid("file", "is required").into());
    }
    Ok(buf)
}

#[derive(Clone, Copy)]
enum Source {
    Native,
    Jira,
}

/// Store an upload and return its dry-run plan.
async fn create_import(
    state: &AppState,
    user: &AuthUser,
    req: Request,
    scope: ScopeKind,
    source: Source,
) -> Result<(StatusCode, Json<Plan>), UploadError> {
    let bytes = read_upload(state, req, LIMITS.max_upload_bytes).await?;
    let (bytes, source_name, mut extra_warnings) = match source {
        Source::Native => (bytes, "oxidocket", Vec::new()),
        Source::Jira => {
            let is_json = bytes
                .iter()
                .find(|b| !b.is_ascii_whitespace())
                .is_some_and(|b| matches!(b, b'{' | b'['));
            let issues = if is_json {
                jira::parse_json(&bytes)?
            } else {
                jira::parse_csv(&bytes)?
            };
            let (mut ds, warnings) = jira::to_dataset(issues)?;
            let key = ds.projects.first().map(|p| p.key.clone());
            let (archive, _) = archive::write(
                &mut ds,
                Scope {
                    kind: ScopeKind::Project,
                    project_key: key,
                },
                Includes {
                    emails: true,
                    password_hashes: false,
                },
                chrono::Utc::now(),
            )
            .map_err(|e| ApiError::Internal(e.into()))?;
            (
                archive,
                if is_json { "jira_json" } else { "jira_csv" },
                warnings,
            )
        }
    };
    let archive: Archive = archive::read(&bytes, &LIMITS)?;
    let mut tx = state.db.begin().await?;
    let stored = store::save(
        &mut tx,
        NewArchive {
            id: Uuid::now_v7(),
            kind: "upload",
            scope,
            source: source_name,
            project_id: None,
            created_by: user.id,
            filename: format!("import-{}.tar.zst", scope.as_str()),
        },
        &bytes,
    )
    .await?;
    let (mut plan, _) = plan::build(
        &mut tx,
        apply::upload_meta(&stored),
        &archive,
        scope,
        &ImportOptions::default(),
    )
    .await?;
    plan.warnings.append(&mut extra_warnings);
    audit::record(
        &mut *tx,
        audit::Entry {
            actor_id: Some(user.id),
            action: "import.upload",
            target_type: "import",
            target_id: stored.id.to_string(),
            project_id: None,
            data: json!({ "scope": scope.as_str(), "source": source_name, "bytes": stored.size_bytes, "sha256": stored.sha256 }),
        },
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(plan)))
}

/// Upload a project archive (administrators: imports create accounts and
/// keep original authors). Returns the dry-run plan; nothing is imported
/// until `POST /imports/{id}/apply`. Send the `.tar.zst` as a multipart file
/// field or as the raw body.
#[utoipa::path(
    post, path = "/projects/import", tag = TAG, operation_id = "uploadProjectImport",
    request_body(content = Vec<u8>, content_type = "multipart/form-data", description = "The archive, as a `file` field (or the raw body)"),
    responses((status = 201, body = Plan), (status = 403, body = Problem), (status = 413, body = Problem), (status = 422, body = Problem))
)]
async fn import_project(
    State(state): State<AppState>,
    admin: AdminUser,
    req: Request,
) -> Result<(StatusCode, Json<Plan>), UploadError> {
    create_import(&state, &admin, req, ScopeKind::Project, Source::Native).await
}

/// Upload a Jira project export: the REST search response JSON
/// (`/rest/api/2/search?jql=project=KEY&fields=*all&expand=names,changelog`)
/// or Jira's CSV export. It is converted and returns the same dry-run plan.
#[utoipa::path(
    post, path = "/projects/import/jira", tag = TAG, operation_id = "uploadJiraImport",
    request_body(content = Vec<u8>, content_type = "multipart/form-data", description = "The Jira export, as a `file` field (or the raw body)"),
    responses((status = 201, body = Plan), (status = 403, body = Problem), (status = 413, body = Problem), (status = 422, body = Problem))
)]
async fn import_jira(
    State(state): State<AppState>,
    admin: AdminUser,
    req: Request,
) -> Result<(StatusCode, Json<Plan>), UploadError> {
    create_import(&state, &admin, req, ScopeKind::Project, Source::Jira).await
}

/// Upload a full-instance archive (administrators). Returns the dry-run plan.
#[utoipa::path(
    post, path = "/admin/import", tag = TAG, operation_id = "uploadInstanceImport",
    request_body(content = Vec<u8>, content_type = "multipart/form-data", description = "The archive, as a `file` field (or the raw body)"),
    responses((status = 201, body = Plan), (status = 403, body = Problem), (status = 413, body = Problem), (status = 422, body = Problem))
)]
async fn import_instance(
    State(state): State<AppState>,
    admin: AdminUser,
    req: Request,
) -> Result<(StatusCode, Json<Plan>), UploadError> {
    create_import(&state, &admin, req, ScopeKind::Instance, Source::Native).await
}

/// An upload of the caller (an administrator), or 404.
async fn own_upload(state: &AppState, admin: &AdminUser, id: Uuid) -> ApiResult<StoredArchive> {
    store::get(&state.db, id)
        .await?
        .filter(|a| a.kind == "upload" && a.created_by == admin.id)
        .ok_or_else(|| ApiError::not_found("import"))
}

async fn dry_run(
    state: &AppState,
    stored: &StoredArchive,
    options: &ImportOptions,
) -> ApiResult<Plan> {
    let bytes = store::load(&state.db, stored.id).await?;
    let archive = archive::read(&bytes, &LIMITS)?;
    let mut conn = state.db.acquire().await?;
    Ok(plan::build(
        &mut conn,
        apply::upload_meta(stored),
        &archive,
        apply::scope_of(stored),
        options,
    )
    .await?
    .0)
}

/// Get an import's plan (as uploaded, without options).
#[utoipa::path(
    get, path = "/imports/{id}", tag = TAG, operation_id = "getImport",
    params(("id" = Uuid, Path, description = "Import id")),
    responses((status = 200, body = Plan), (status = 404, body = Problem))
)]
async fn get_import(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Plan>> {
    let stored = own_upload(&state, &admin, id).await?;
    Ok(Json(
        dry_run(&state, &stored, &ImportOptions::default()).await?,
    ))
}

/// Dry run with options (new project keys, user mapping): see what applying
/// them would do. Writes nothing.
#[utoipa::path(
    post, path = "/imports/{id}/plan", tag = TAG, operation_id = "planImport",
    params(("id" = Uuid, Path, description = "Import id")),
    request_body = ImportOptions,
    responses((status = 200, body = Plan), (status = 404, body = Problem), (status = 422, body = Problem))
)]
async fn plan_import(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<Uuid>,
    JsonBody(options): JsonBody<ImportOptions>,
) -> ApiResult<Json<Plan>> {
    let stored = own_upload(&state, &admin, id).await?;
    Ok(Json(dry_run(&state, &stored, &options).await?))
}

/// Apply an import with options. It runs as a job in one transaction: all of
/// it is imported, or nothing. Refused (422) while the plan has errors.
#[utoipa::path(
    post, path = "/imports/{id}/apply", tag = TAG, operation_id = "applyImport",
    params(("id" = Uuid, Path, description = "Import id")),
    request_body = ImportOptions,
    responses((status = 202, body = JobStarted), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
async fn apply_import(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<Uuid>,
    JsonBody(options): JsonBody<ImportOptions>,
) -> ApiResult<(StatusCode, Json<JobStarted>)> {
    own_upload(&state, &admin, id).await?;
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
    let bytes = store::load(&mut *tx, id).await?;
    let archive = archive::read(&bytes, &LIMITS)?;
    let (plan, _) = plan::build(
        &mut tx,
        apply::upload_meta(&stored),
        &archive,
        apply::scope_of(&stored),
        &options,
    )
    .await?;
    if !plan.ready {
        return Err(ApiError::Validation(
            [("plan".to_owned(), plan.errors)].into(),
        ));
    }
    let payload = serde_json::to_value(ImportJob {
        import_id: id,
        options,
    })
    .map_err(anyhow::Error::from)?;
    let job_id = jobs::enqueue(&mut *tx, IMPORT_JOB, payload, Some(admin.id)).await?;
    sqlx::query("UPDATE portability_archives SET apply_job_id = $2 WHERE id = $1")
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
    responses((status = 204), (status = 404, body = Problem))
)]
async fn delete_import(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    own_upload(&state, &admin, id).await?;
    store::delete(&state.db, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> OpenApiRouter<AppState> {
    // Uploads stream past the global 10 MiB body limit up to the import limit
    // (plus room for multipart framing); `read_upload` enforces the file size.
    let body_limit =
        usize::try_from(LIMITS.max_upload_bytes.saturating_add(1 << 20)).unwrap_or(usize::MAX);
    let uploads = OpenApiRouter::new()
        .routes(routes!(import_project))
        .routes(routes!(import_jira))
        .routes(routes!(import_instance))
        .layer(DefaultBodyLimit::max(body_limit));
    OpenApiRouter::new()
        .routes(routes!(export_project))
        .routes(routes!(export_instance))
        .routes(routes!(download_export))
        .routes(routes!(get_import, delete_import))
        .routes(routes!(plan_import))
        .routes(routes!(apply_import))
        .merge(uploads)
}
