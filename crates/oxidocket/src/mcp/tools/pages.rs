// SPDX-License-Identifier: MPL-2.0

//! The tools for pages: their input schemas and what each does.
//!
//! What a key may reach is decided in the REST handlers (`pages::access`,
//! `search::guard::page_scope`), also for personal spaces. Here a page is only
//! put in the form an agent can use: its text in parts, and only where it was
//! asked for. A key that may create pages but not read them learns nothing of
//! what is there from the answer.

use serde::Deserialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{Args, Ctx, MAX_CURSOR, MAX_NAME, Tool, project_key};
use crate::{
    auth::grants::{self, Grant},
    config::origin,
    mcp::api::ToolError,
    pages::{MAX_BODY, MAX_TITLE, paths},
    search::quick::MAX_QUERY_LEN,
};

#[derive(Debug, Clone, Copy)]
pub(super) enum Kind {
    Search,
    List,
    Get,
    Create,
    Update,
    Move,
    Delete,
}

const SEARCH_DEFAULT: u32 = 20;
const SEARCH_MAX: u32 = 50;
const LIST_DEFAULT: u32 = 100;
const LIST_MAX: u32 = 200;
/// Characters of a text in one answer.
const PART_DEFAULT: usize = 20_000;
const PART_MAX: usize = 50_000;

/// The most characters of an address: it has the names of all pages above.
const MAX_ADDRESS: usize = 8_000;

const PAGE_REF: &str = "The page's `id` or `short_id`.";
const PLACE: &str = "Project key such as `OXI`, or project id. A personal project, if this key may use them: its id, `~name` for the one at `/u/name`, or `~me` for the key owner's own.";

pub(super) fn schema(kind: Kind) -> Value {
    let (required, properties) = match kind {
        Kind::Search => (
            json!(["query"]),
            json!({
                "query": { "type": "string", "minLength": 1, "maxLength": MAX_QUERY_LEN,
                    "description": "Words that must all appear in the title or text; the beginning of a word is enough. At least 3 characters, or 1 in a script without spaces, such as Chinese." },
                "project": { "type": "string", "maxLength": MAX_NAME, "description": format!("Search only here. {PLACE}") },
                "limit": { "type": "integer", "minimum": 1, "maximum": SEARCH_MAX, "default": SEARCH_DEFAULT }
            }),
        ),
        Kind::List => (
            json!([]),
            json!({
                "project": { "type": "string", "maxLength": MAX_NAME, "description": format!("List its top level. {PLACE}") },
                "parent": { "type": "string", "maxLength": MAX_NAME, "description": format!("List what is directly below this page. {PAGE_REF}") },
                "limit": { "type": "integer", "minimum": 1, "maximum": LIST_MAX, "default": LIST_DEFAULT },
                "cursor": { "type": "string", "maxLength": MAX_CURSOR, "description": "`next_cursor` of the previous page of the same list." }
            }),
        ),
        Kind::Get => (
            json!(["page"]),
            json!({
                "page": { "type": "string", "maxLength": MAX_ADDRESS,
                    "description": "The page's `id`, `short_id` or address, e.g. `/p/k7m2qx9a` or `https://…/projects/OXI/pages/guides/install-k7m2qx9a`." },
                "offset": { "type": "integer", "minimum": 0, "default": 0,
                    "description": "Where in the text to start, in characters: `next_offset` of the previous part." },
                "max_chars": { "type": "integer", "minimum": 1, "maximum": PART_MAX, "default": PART_DEFAULT }
            }),
        ),
        Kind::Create => (
            json!(["project", "title"]),
            json!({
                "project": { "type": "string", "maxLength": MAX_NAME, "description": PLACE },
                "title": { "type": "string", "minLength": 1, "maxLength": MAX_TITLE },
                "body": { "type": "string", "maxLength": MAX_BODY, "description": "Markdown." },
                "parent": { "type": "string", "format": "uuid", "maxLength": MAX_NAME, "description": "The `id` of the page to put it under. Default: the top level." },
                "after": { "type": "string", "format": "uuid", "maxLength": MAX_NAME, "description": "The `id` of the page to put it after, under the same parent. Default: last." }
            }),
        ),
        Kind::Update => (
            json!(["page", "version"]),
            json!({
                "page": { "type": "string", "maxLength": MAX_NAME, "description": PAGE_REF },
                "version": { "type": "integer", "description": "The `version` you read. The change is refused if the page has another one by now." },
                "title": { "type": "string", "minLength": 1, "maxLength": MAX_TITLE },
                "body": { "type": "string", "maxLength": MAX_BODY,
                    "description": "Markdown. Replaces the whole text: read all parts of a long page first." }
            }),
        ),
        Kind::Move => (
            json!(["page", "parent"]),
            json!({
                "page": { "type": "string", "maxLength": MAX_NAME, "description": PAGE_REF },
                "parent": { "type": ["string", "null"], "format": "uuid", "maxLength": MAX_NAME,
                    "description": "The `id` of the page to put it under, in the same project; null for the top level." },
                "before": { "type": "string", "format": "uuid", "maxLength": MAX_NAME, "description": "The `id` of the page to put it before, under the new parent." },
                "after": { "type": "string", "format": "uuid", "maxLength": MAX_NAME, "description": "The `id` of the page to put it after, under the new parent. Default: last." }
            }),
        ),
        Kind::Delete => (
            json!(["page"]),
            json!({ "page": { "type": "string", "maxLength": MAX_NAME, "description": PAGE_REF } }),
        ),
    };
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": required,
        "properties": properties,
    })
}

pub(super) async fn run(
    kind: Kind,
    ctx: &Ctx<'_>,
    tool: &Tool,
    args: Args,
) -> Result<Value, ToolError> {
    match kind {
        Kind::Search => search(ctx, tool, args.read().await?).await,
        Kind::List => list(ctx, tool, args.read().await?).await,
        Kind::Get => get(ctx, tool, args.read().await?).await,
        Kind::Create => create(ctx, tool, args.read().await?).await,
        Kind::Update => update(ctx, tool, args.read().await?).await,
        Kind::Move => move_page(ctx, tool, args.read().await?).await,
        Kind::Delete => delete(ctx, tool, args.read().await?).await,
    }
}

// ------------------------------------------------------------- references

/// The id or short id of a page.
fn page_ref(raw: &str) -> Result<String, ToolError> {
    let s = raw.trim();
    if let Ok(id) = Uuid::try_parse(s) {
        return Ok(id.to_string());
    }
    if paths::is_short_id(s) {
        return Ok(s.to_owned());
    }
    Err(ToolError::new(format!(
        "{s:?} is not a page id; use the `id` or `short_id` from search_pages, list_pages or get_page"
    )))
}

/// Where a page is put, or what it is put next to: REST takes the full id.
fn place_ref(field: &str, raw: &str) -> Result<Value, ToolError> {
    Uuid::try_parse(raw.trim())
        .map(|id| json!(id))
        .map_err(|_| {
            ToolError::new(format!(
                "{field}: {raw:?} is not the `id` of a page (a UUID)"
            ))
        })
}

/// The key or id of a project, or a personal space as REST takes it.
fn project_or_space(raw: &str) -> Result<String, ToolError> {
    let s = raw.trim();
    match s.strip_prefix('~') {
        Some(name) if !name.is_empty() => Ok(s.to_owned()),
        _ => project_key(s).ok_or_else(|| {
            ToolError::new(format!(
                "{s:?} is not a project key like OXI, a project id, nor a personal project like ~name"
            ))
        }),
    }
}

/// The path in the address of a page on this server: `None` if `raw` is no
/// address.
fn path_of(raw: &str, public_url: &str) -> Result<Option<String>, ToolError> {
    let path = if raw.starts_with('/') {
        raw
    } else if raw.starts_with("https://") || raw.starts_with("http://") {
        let own = origin(public_url);
        if own.is_none() || origin(raw) != own {
            return Err(ToolError::new(format!(
                "{raw:?} is not an address of this OxiDocket"
            )));
        }
        let after_scheme = raw.split_once("://").map_or(raw, |(_, rest)| rest);
        after_scheme.find('/').map_or("/", |at| &after_scheme[at..])
    } else {
        return Ok(None);
    };
    Ok(path.split(['?', '#']).next().map(str::to_owned))
}

// ------------------------------------------------------------------ shapes

/// A page as every tool returns it: where and what it is, without its text.
fn outline(mut page: Value) -> Value {
    if let Some(page) = page.as_object_mut() {
        // The role is the person's, which a tool may not have in full.
        for field in ["body", "my_role", "attachments", "attachments_complete"] {
            page.remove(field);
        }
    }
    page
}

/// A page with the part of its text from `offset`.
fn with_part(page: Value, offset: usize, max: usize) -> Value {
    let body = page["body"].as_str().unwrap_or_default().to_owned();
    let length = body.chars().count();
    let part: String = body.chars().skip(offset).take(max).collect();
    let end = offset.saturating_add(max);
    let files = ["attachments", "attachments_complete"].map(|field| (field, page[field].clone()));
    let mut page = outline(page);
    page["body"] = json!(part);
    page["body_length"] = json!(length);
    page["offset"] = json!(offset);
    page["next_offset"] = json!((end < length).then_some(end));
    for (field, files) in files {
        page[field] = files;
    }
    page
}

// ------------------------------------------------------------------- tools

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    query: String,
    project: Option<String>,
    limit: Option<u32>,
}

async fn search(ctx: &Ctx<'_>, tool: &Tool, args: SearchArgs) -> Result<Value, ToolError> {
    let limit = args.limit.unwrap_or(SEARCH_DEFAULT).clamp(1, SEARCH_MAX);
    let mut query = vec![("q", args.query), ("limit", limit.to_string())];
    if let Some(project) = &args.project {
        query.push(("project", project_or_space(project)?));
    }
    ctx.api
        .call(tool.grant, &grants::SEARCH_PAGES, &[], &query, None)
        .await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    project: Option<String>,
    parent: Option<String>,
    limit: Option<u32>,
    cursor: Option<String>,
}

async fn list(ctx: &Ctx<'_>, tool: &Tool, args: ListArgs) -> Result<Value, ToolError> {
    let (route, name, value) = match (&args.project, &args.parent) {
        (Some(project), None) => (&grants::LIST_TOP_PAGES, "key", project_or_space(project)?),
        (None, Some(parent)) => (&grants::LIST_CHILD_PAGES, "page", page_ref(parent)?),
        _ => return Err(ToolError::new("give either project or parent")),
    };
    let limit = args.limit.unwrap_or(LIST_DEFAULT).clamp(1, LIST_MAX);
    let mut query = vec![("limit", limit.to_string())];
    if let Some(cursor) = args.cursor {
        query.push(("cursor", cursor));
    }
    ctx.api
        .call(tool.grant, route, &[(name, value.as_str())], &query, None)
        .await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GetArgs {
    page: String,
    #[serde(default)]
    offset: usize,
    max_chars: Option<usize>,
}

async fn get(ctx: &Ctx<'_>, tool: &Tool, args: GetArgs) -> Result<Value, ToolError> {
    let page = if let Some(path) = path_of(args.page.trim(), ctx.public_url)? {
        let query = [("path", path)];
        ctx.api
            .call(tool.grant, &grants::RESOLVE_PAGE, &[], &query, None)
            .await?
    } else {
        let id = page_ref(&args.page)?;
        ctx.api
            .call(tool.grant, &grants::GET_PAGE, &[("page", &id)], &[], None)
            .await?
    };
    let max = args.max_chars.unwrap_or(PART_DEFAULT).clamp(1, PART_MAX);
    Ok(json!({ "page": with_part(page, args.offset, max) }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateArgs {
    project: String,
    title: String,
    body: Option<String>,
    parent: Option<String>,
    after: Option<String>,
}

async fn create(ctx: &Ctx<'_>, tool: &Tool, args: CreateArgs) -> Result<Value, ToolError> {
    let project = project_or_space(&args.project)?;
    let mut body = Map::from_iter([("title".to_owned(), json!(args.title))]);
    if let Some(text) = args.body {
        body.insert("body".into(), json!(text));
    }
    if let Some(parent) = &args.parent {
        body.insert("parent_id".into(), place_ref("parent", parent)?);
    }
    if let Some(after) = &args.after {
        body.insert("after_id".into(), place_ref("after", after)?);
    }
    let params = [("key", project.as_str())];
    let body = Some(Value::Object(body));
    let page = ctx
        .api
        .call(tool.grant, &grants::CREATE_PAGE, &params, &[], body)
        .await?;
    if ctx.ident.grants.contains(&Grant::PagesRead) {
        return Ok(json!({ "page": outline(page) }));
    }
    // The path has the titles above it, and its slug a number if another page
    // has the same title.
    let short = page["short_id"].as_str().unwrap_or_default();
    Ok(json!({ "page": { "id": page["id"], "path": format!("/p/{short}") } }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateArgs {
    page: String,
    version: i32,
    title: Option<String>,
    body: Option<String>,
}

async fn update(ctx: &Ctx<'_>, tool: &Tool, args: UpdateArgs) -> Result<Value, ToolError> {
    let id = page_ref(&args.page)?;
    let mut patch = Map::from_iter([("version".to_owned(), json!(args.version))]);
    if let Some(title) = args.title {
        patch.insert("title".into(), json!(title));
    }
    if let Some(text) = args.body {
        patch.insert("body".into(), json!(text));
    }
    if patch.len() == 1 {
        return Err(ToolError::new("nothing to do: give a title or a body"));
    }
    let params = [("page", id.as_str())];
    let patch = Some(Value::Object(patch));
    let page = ctx
        .api
        .call(tool.grant, &grants::UPDATE_PAGE, &params, &[], patch)
        .await
        .map_err(|mut e| {
            // The page as it is now, without its text, which may be long.
            if let Some(data) = &mut e.data {
                data["current"] = outline(data["current"].take());
                e.message.push_str("; read it again and redo the change");
            }
            e
        })?;
    Ok(json!({ "page": outline(page) }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MoveArgs {
    page: String,
    #[serde(deserialize_with = "Option::deserialize")]
    parent: Option<String>,
    before: Option<String>,
    after: Option<String>,
}

async fn move_page(ctx: &Ctx<'_>, tool: &Tool, args: MoveArgs) -> Result<Value, ToolError> {
    let id = page_ref(&args.page)?;
    if args.before.is_some() && args.after.is_some() {
        return Err(ToolError::new("give before or after, not both"));
    }
    let mut to = Map::from_iter([("parent_id".to_owned(), Value::Null)]);
    for (field, name, value) in [
        ("parent_id", "parent", &args.parent),
        ("before_id", "before", &args.before),
        ("after_id", "after", &args.after),
    ] {
        if let Some(value) = value {
            to.insert(field.into(), place_ref(name, value)?);
        }
    }
    let params = [("page", id.as_str())];
    let to = Some(Value::Object(to));
    let page = ctx
        .api
        .call(tool.grant, &grants::MOVE_PAGE, &params, &[], to)
        .await?;
    Ok(json!({ "page": outline(page) }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteArgs {
    page: String,
}

async fn delete(ctx: &Ctx<'_>, tool: &Tool, args: DeleteArgs) -> Result<Value, ToolError> {
    let id = page_ref(&args.page)?;
    let params = [("page", id.as_str())];
    ctx.api
        .call(tool.grant, &grants::DELETE_PAGE, &params, &[], None)
        .await?;
    Ok(json!({ "trashed": true, "page": id }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_of_this_server_only() {
        let own = "https://oxi.example.com";
        let path = |raw: &str| path_of(raw, own);
        for (raw, expected) in [
            ("/p/k7m2qx9a", "/p/k7m2qx9a"),
            ("/p/k7m2qx9a#part", "/p/k7m2qx9a"),
            ("https://oxi.example.com/u/ada/x?y=/z", "/u/ada/x"),
            ("https://OXI.example.com:443/p/k7m2qx9a", "/p/k7m2qx9a"),
            ("https://oxi.example.com", "/"),
        ] {
            assert_eq!(path(raw).unwrap().as_deref(), Some(expected), "{raw}");
        }
        assert_eq!(path("k7m2qx9a").unwrap(), None);
        for bad in [
            "https://evil.example/p/k7m2qx9a",
            "http://oxi.example.com/p/k7m2qx9a",
            "https://oxi.example.com@evil.example/p/k7m2qx9a",
        ] {
            assert!(path(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn parts_are_counted_in_characters() {
        let page = json!({ "body": "äöü😀x", "my_role": "member" });
        let part = with_part(page.clone(), 1, 3);
        assert_eq!(part["body"], "öü😀");
        assert_eq!(
            (&part["body_length"], &part["next_offset"]),
            (&json!(5), &json!(4))
        );
        assert!(part.get("my_role").is_none());
        assert_eq!(with_part(page.clone(), 4, 1)["next_offset"], Value::Null);
        assert_eq!(with_part(page, usize::MAX, 9)["body"], "");
    }
}
