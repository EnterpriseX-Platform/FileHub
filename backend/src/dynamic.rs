//! Dynamic folders: a basket browsed as a folder tree built from values on its
//! files, level by level, in the order the basket's Settings set (field keys or
//! the built-in values below). Nothing is stored or moved; a different order
//! regroups the same files at once, and two files with the same value always
//! share one "folder".

use std::sync::Arc;

use axum::{extract::{Path, Query, State}, Json};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::acl::{self, VIEW};
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::handlers::FILE_COLS;
use crate::models::File;
use crate::state::AppState;

/// Built-in levels: key, label.
pub const BUILT_IN: [(&str, &str); 5] = [
    ("_year", "Fiscal year"),
    ("_org", "Agency"),
    ("_system", "Source system"),
    ("_stage", "Stage"),
    ("_screen", "Screen"),
];

/// SQL for a level's value on `files f` (with `file_origin o`), never NULL ('' = not given).
fn expr(key: &str) -> Option<String> {
    let tag = |p: &str| format!("substring(f.tags from '\"{p}:([^\"]+)\"')");
    Some(match key {
        "_year" => format!("COALESCE({}, '')", tag("fy")),
        "_org" => format!("COALESCE(NULLIF(trim(o.org_code), ''), NULLIF({}, 'unassigned'), '')", tag("org")),
        "_system" => format!("COALESCE(NULLIF(trim(o.source_system), ''), {}, '')", tag("system")),
        "_stage" => format!("COALESCE({}, '')", tag("stage")),
        "_screen" => "COALESCE(NULLIF(trim(o.screen), ''), '')".into(),
        k if !k.is_empty() && k.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') => format!(
            "COALESCE(trim(CASE WHEN f.metadata ~ '^\\s*[{{]' THEN f.metadata::jsonb ->> '{k}' END), '')"
        ),
        _ => return None,
    })
}

#[derive(Debug, Deserialize)]
pub struct DynQuery {
    /// Values chosen so far, one per level, as a JSON array of strings ("" = not given).
    pub path: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

/// GET /api/baskets/:id/dynamic?path=["2570","01007"] — the next level's groups
/// (value, label, files) or, below the last level, the files themselves.
pub async fn browse(State(s): State<Arc<AppState>>, user: AuthUser, Path(sys): Path<String>, Query(q): Query<DynQuery>) -> ApiResult<Json<Value>> {
    acl::require_folder(&s.db, &user.0, &sys, None, VIEW).await?;
    let levels: Vec<String> = sqlx::query_scalar("SELECT dynamic_folders FROM systems WHERE id = $1 AND deleted_at IS NULL")
        .bind(&sys).fetch_optional(&s.db).await?.ok_or(ApiError::NotFound)?;
    if levels.is_empty() { return Err(ApiError::BadRequest("This basket has no dynamic folders.".into())); }
    let path: Vec<String> = match q.path.as_deref().filter(|p| !p.trim().is_empty()) {
        Some(p) => serde_json::from_str(p).map_err(|_| ApiError::BadRequest("path must be a JSON array of strings".into()))?,
        None => vec![],
    };
    if path.len() > levels.len() { return Err(ApiError::BadRequest("path is deeper than the dynamic folders".into())); }

    let mut where_sql = String::from("f.system_id = $1 AND f.deleted_at IS NULL");
    let mut binds: Vec<String> = vec![sys.clone()];
    for (i, v) in path.iter().enumerate() {
        let e = expr(&levels[i]).ok_or_else(|| ApiError::BadRequest(format!("unknown level {}", levels[i])))?;
        binds.push(v.clone());
        where_sql.push_str(&format!(" AND {e} = ${}", binds.len()));
    }
    let from = "files f LEFT JOIN file_origin o ON o.file_id = f.id";

    if path.len() < levels.len() {
        let key = &levels[path.len()];
        let e = expr(key).ok_or_else(|| ApiError::BadRequest(format!("unknown level {key}")))?;
        let sql = format!("SELECT {e} AS v, count(*)::bigint FROM {from} WHERE {where_sql} GROUP BY 1 ORDER BY 1 LIMIT 2000");
        let mut qq = sqlx::query_as::<_, (String, i64)>(&sql);
        for b in &binds { qq = qq.bind(b); }
        let rows = qq.fetch_all(&s.db).await?;
        // Agencies and people read better by name.
        let mut groups = Vec::with_capacity(rows.len());
        for (v, n) in rows {
            let label: Option<String> = if v.is_empty() { Some("Not specified".into()) } else if key == "_org" {
                sqlx::query_scalar("SELECT name FROM orgs WHERE code = $1 LIMIT 1").bind(&v).fetch_optional(&s.db).await?
            } else {
                let ft: Option<String> = sqlx::query_scalar("SELECT field_type FROM basket_fields WHERE system_id = $1 AND key = $2").bind(&sys).bind(key).fetch_optional(&s.db).await?;
                match ft.as_deref() {
                    Some("org") => sqlx::query_scalar("SELECT name FROM orgs WHERE code = $1 LIMIT 1").bind(&v).fetch_optional(&s.db).await?,
                    Some("user") => sqlx::query_scalar("SELECT display_name FROM users WHERE lower(email) = lower($1) LIMIT 1").bind(&v).fetch_optional(&s.db).await?,
                    _ => None,
                }
            };
            groups.push(json!({ "value": v, "label": label.map(|l| if v.is_empty() || l == v { l } else { format!("{l} ({v})") }).unwrap_or_else(|| v.clone()), "files": n }));
        }
        return Ok(Json(json!({ "levels": levels, "level": key, "groups": groups })));
    }

    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let offset = q.offset.unwrap_or(0).max(0);
    let cols = FILE_COLS.split(',').map(|c| format!("f.{}", c.trim())).collect::<Vec<_>>().join(", ");
    let sql = format!("SELECT {cols} FROM {from} WHERE {where_sql} ORDER BY f.modified_at DESC LIMIT {limit} OFFSET {offset}");
    let mut qq = sqlx::query_as::<_, File>(&sql);
    for b in &binds { qq = qq.bind(b); }
    let files = qq.fetch_all(&s.db).await?;
    let csql = format!("SELECT count(*)::bigint FROM {from} WHERE {where_sql}");
    let mut cq = sqlx::query_scalar::<_, i64>(&csql);
    for b in &binds { cq = cq.bind(b); }
    let total = cq.fetch_one(&s.db).await?;
    Ok(Json(json!({ "levels": levels, "files": files, "total": total })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_build_sql_and_reject_odd_keys() {
        assert!(expr("_year").unwrap().contains("fy"));
        assert!(expr("docno").unwrap().contains("->> 'docno'"));
        assert!(expr("x'; drop").is_none());
        assert!(expr("").is_none());
    }
}
