//! Fiscal-year folder layout for one basket.
//!
//! ```text
//! <fiscal year>/<parent organisation>/<organisation>/<main group>/<source system>[/<stage>]
//! <fiscal year>/<support group>            (support systems, one folder, tagged system:<CODE>)
//! ```
//!
//! Turned on per basket by a `layout_settings` row. Source systems
//! (`layout_sources`) say whether they belong to the main group or the support
//! group and whether their folder keeps every version. Stages
//! (`layout_stages`) are kept per fiscal year; a stage folder is named
//! "<code> <name>" and is renamed when the stage's name changes.
//!
//! Years (the current and the next one) and the support folder are created
//! ahead by the worker; everything below is created when the first file
//! arrives. Access: an organisation's folder (and its parent's) is granted to
//! that organisation only; in the support folder each file is granted to the
//! organisation that uploaded it. Admins see everything.

use std::sync::Arc;

use axum::{extract::{Path, State}, Json};
use chrono::Datelike;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;

use crate::auth::{AdminUser, User};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Settings {
    pub system_id: String,
    pub current_year: Option<i32>,
    pub fy_start_month: i32,
    pub year_offset: i32,
    pub main_name: String,
    pub support_name: String,
    pub support_enabled: bool,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Source {
    pub code: String,
    pub folder_name: String,
    pub grp: String,
    pub keep_versions: bool,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Org {
    pub id: String,
    pub code: String,
    pub name: String,
    pub parent_id: Option<String>,
}

/// Where a placed file goes.
pub struct Placement {
    pub system_id: String,
    pub folder_id: String,
    pub org_id: Option<String>,
    pub tags: Vec<String>,
    /// Grant the file to this organisation (support folder).
    pub grant_org: Option<String>,
}

/// What the caller told us about a file.
#[derive(Default, Debug, Clone)]
pub struct Hint {
    pub org_code: Option<String>,
    pub source_code: Option<String>,
    pub fiscal_year: Option<i32>,
    pub stage_code: Option<String>,
    pub stage_name: Option<String>,
    pub referer: Option<String>,
}

impl Hint {
    pub fn is_empty(&self) -> bool { self.org_code.is_none() && self.source_code.is_none() }
}

impl Settings {
    /// Folder for files whose organisation is not known yet.
    pub fn unassigned_name(&self) -> String { "Unassigned organisation".into() }
}

const SETTINGS_COLS: &str = "system_id, current_year, fy_start_month, year_offset, main_name, support_name, support_enabled";

/// The first basket with the layout on (the old single-basket admin routes use it).
pub async fn settings(db: &PgPool) -> Option<Settings> {
    all_settings(db).await.into_iter().next()
}

/// Every basket with the layout on.
pub async fn all_settings(db: &PgPool) -> Vec<Settings> {
    // A deleted basket's layout no longer takes files.
    sqlx::query_as(&format!("SELECT {SETTINGS_COLS} FROM layout_settings WHERE enabled AND system_id IN (SELECT id FROM systems WHERE deleted_at IS NULL) ORDER BY system_id"))
        .fetch_all(db).await.unwrap_or_default()
}

/// The layout of one basket (on or off).
async fn settings_of(db: &PgPool, sys: &str) -> ApiResult<Option<(Settings, bool)>> {
    let row: Option<(bool,)> = sqlx::query_as("SELECT enabled FROM layout_settings WHERE system_id = $1").bind(sys).fetch_optional(db).await?;
    let Some((on,)) = row else { return Ok(None) };
    let st: Settings = sqlx::query_as(&format!("SELECT {SETTINGS_COLS} FROM layout_settings WHERE system_id = $1")).bind(sys).fetch_one(db).await?;
    Ok(Some((st, on)))
}

/// The fiscal year files are filed under now: the configured one, else from the date.
pub fn current_year(st: &Settings) -> i32 {
    if let Some(y) = st.current_year { return y; }
    let now = chrono::Utc::now();
    let y = now.year() + if now.month() as i32 >= st.fy_start_month && st.fy_start_month > 1 { 1 } else { 0 };
    y + st.year_offset
}

/// A source system code that is not registered in the basket's layout yet but
/// was sent by a caller targeting that basket: filed in the main group under a
/// folder of its own name, like a registered one. Only plain codes qualify.
pub fn unregistered_source(code: &str) -> Option<Source> {
    let c = code.trim();
    let ok = !c.is_empty() && c.len() <= 32 && c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_');
    ok.then(|| Source { code: c.to_uppercase(), folder_name: c.to_uppercase(), grp: "main".into(), keep_versions: false })
}

/// The source system of a file in basket `sys`. `own` = the basket the caller
/// targets (its connector's basket, or the one its page maps to): there an
/// unregistered systemCode still files through the layout.
async fn source_for(db: &PgPool, sys: &str, h: &Hint, own: bool) -> ApiResult<Option<Source>> {
    if let Some(code) = h.source_code.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        let known: Option<Source> = sqlx::query_as("SELECT code, folder_name, grp, keep_versions FROM layout_sources WHERE system_id = $1 AND upper(code) = upper($2)")
            .bind(sys).bind(code).fetch_optional(db).await?;
        if known.is_some() { return Ok(known); }
        // A code this basket doesn't list (e.g. a shared code another basket owns):
        // the uploading page's own row in this basket decides, else the code as sent.
        if let Some(by_page) = source_by_page(db, sys, h).await? { return Ok(Some(by_page)); }
        return Ok(if own { unregistered_source(code) } else { None });
    }
    source_by_page(db, sys, h).await
}

/// The source row of basket `sys` whose page paths match the uploading page.
async fn source_by_page(db: &PgPool, sys: &str, h: &Hint) -> ApiResult<Option<Source>> {
    let referer = h.referer.as_deref().unwrap_or("").to_lowercase();
    if referer.is_empty() { return Ok(None); }
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT code, lower(p) FROM layout_sources, unnest(path_prefixes) p WHERE system_id = $1",
    ).bind(sys).fetch_all(db).await?;
    let mut rows = rows;
    rows.sort_by_key(|(_, p)| std::cmp::Reverse(p.len()));
    let Some(code) = rows.into_iter().find(|(_, p)| crate::connectors::prefix_matches(&referer, p))
        .map(|(c, _)| c) else { return Ok(None) };
    Ok(sqlx::query_as("SELECT code, folder_name, grp, keep_versions FROM layout_sources WHERE system_id = $1 AND code = $2")
        .bind(sys).bind(code).fetch_optional(db).await?)
}

pub(crate) async fn org_by_code(db: &PgPool, code: &str) -> ApiResult<Option<Org>> {
    Ok(sqlx::query_as("SELECT id, code, name, parent_id FROM orgs WHERE code = $1 AND status = 'Active'")
        .bind(code.trim()).fetch_optional(db).await?)
}

async fn org_by_id(db: &PgPool, id: &str) -> ApiResult<Option<Org>> {
    Ok(sqlx::query_as("SELECT id, code, name, parent_id FROM orgs WHERE id = $1")
        .bind(id).fetch_optional(db).await?)
}

/// A name folders accept: no slashes (a look-alike is used), at most 200 characters.
pub fn folder_name(n: &str) -> String {
    let n: String = n.trim().replace('/', "\u{FF0F}").replace('\\', "\u{FF3C}").chars().take(200).collect();
    if n.is_empty() || n == "." || n == ".." { "_".into() } else { n }
}

/// Options for a folder the layout creates.
#[derive(Default, Clone, Copy)]
struct FolderOpts { inherit: bool, keep_versions: Option<bool> }

/// The folder for `key` under `parent`, created (encrypted) when missing; its name follows `name`.
async fn ensure(db: &PgPool, sys: &str, key: &str, parent: Option<&str>, name: &str, org: Option<&str>, o: FolderOpts) -> ApiResult<String> {
    let name = folder_name(name);
    let name = name.as_str();
    if let Some((id, cur)) = sqlx::query_as::<_, (String, String)>(
        "SELECT f.id, f.name FROM layout_folders l JOIN folders f ON f.id = l.folder_id WHERE l.system_id = $1 AND l.path_key = $2 AND f.deleted_at IS NULL",
    ).bind(sys).bind(key).fetch_optional(db).await? {
        if cur != name { sqlx::query("UPDATE folders SET name = $2 WHERE id = $1").bind(&id).bind(name).execute(db).await?; }
        return Ok(id);
    }
    // The folder remembered for this path was deleted (e.g. someone removed a test
    // folder): forget it, or the insert below would lose to the stale row and hand
    // back the deleted folder (files refused, or filed under a folder nobody sees).
    sqlx::query("DELETE FROM layout_folders l USING folders f WHERE l.system_id = $1 AND l.path_key = $2 AND f.id = l.folder_id AND f.deleted_at IS NOT NULL")
        .bind(sys).bind(key).execute(db).await?;
    let id = crate::new_id();
    let mut tx = db.begin().await?;
    sqlx::query("INSERT INTO folders (id, system_id, org_id, parent_id, name, owner, encrypted, inherit) VALUES ($1,$2,$3,$4,$5,'FileHub',true,$6)")
        .bind(&id).bind(sys).bind(org).bind(parent).bind(name).bind(o.inherit).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO basket_policies (scope_type, scope_id, encrypt, keep_versions) VALUES ('folder',$1,true,$2) ON CONFLICT (scope_type, scope_id) DO NOTHING")
        .bind(&id).bind(o.keep_versions).execute(&mut *tx).await?;
    // Two uploads racing for the same folder: the first one wins, the other reuses it.
    let won = sqlx::query("INSERT INTO layout_folders (system_id, path_key, folder_id) VALUES ($1,$2,$3) ON CONFLICT DO NOTHING")
        .bind(sys).bind(key).bind(&id).execute(&mut *tx).await?.rows_affected() == 1;
    if won { tx.commit().await?; return Ok(id); }
    tx.rollback().await?;
    Ok(sqlx::query_scalar("SELECT l.folder_id FROM layout_folders l JOIN folders f ON f.id = l.folder_id WHERE l.system_id = $1 AND l.path_key = $2 AND f.deleted_at IS NULL")
        .bind(sys).bind(key).fetch_one(db).await?)
}

/// A folder made by a basket's folder rule: inherits access, made once per path.
pub(crate) async fn ensure_folder(db: &PgPool, sys: &str, key: &str, parent: Option<&str>, name: &str) -> ApiResult<String> {
    // A folder of that name already there (e.g. one a person made) is used, not a second one beside it.
    let known: Option<String> = sqlx::query_scalar(
        "SELECT f.id FROM layout_folders l JOIN folders f ON f.id = l.folder_id WHERE l.system_id = $1 AND l.path_key = $2 AND f.deleted_at IS NULL",
    ).bind(sys).bind(key).fetch_optional(db).await?;
    if known.is_none() {
        let fname = folder_name(name);
        let same: Option<String> = sqlx::query_scalar(
            "SELECT id FROM folders WHERE system_id = $1 AND parent_id IS NOT DISTINCT FROM $2 AND lower(name) = lower($3) AND deleted_at IS NULL ORDER BY created_at LIMIT 1",
        ).bind(sys).bind(parent).bind(&fname).fetch_optional(db).await?;
        if let Some(id) = same {
            sqlx::query("INSERT INTO layout_folders (system_id, path_key, folder_id) VALUES ($1,$2,$3) ON CONFLICT (system_id, path_key) DO UPDATE SET folder_id = EXCLUDED.folder_id")
                .bind(sys).bind(key).bind(&id).execute(db).await?;
            return Ok(id);
        }
    }
    ensure(db, sys, key, parent, name, None, FolderOpts { inherit: true, keep_versions: None }).await
}

async fn grant(db: &PgPool, sys: &str, rtype: &str, rid: &str, org_id: &str, level: i16) -> ApiResult<()> {
    grant_to(db, sys, rtype, rid, &format!("org:{org_id}"), level).await
}

async fn grant_to(db: &PgPool, sys: &str, rtype: &str, rid: &str, principal: &str, level: i16) -> ApiResult<()> {
    sqlx::query("INSERT INTO acl_entries (id, system_id, resource_type, resource_id, principal, level, granted_by) VALUES ($1,$2,$3,$4,$5,$6,'layout')
                 ON CONFLICT (resource_type, resource_id, principal) DO NOTHING")
        .bind(crate::new_id()).bind(sys).bind(rtype).bind(rid).bind(principal).bind(level).execute(db).await?;
    Ok(())
}

async fn year_folder(db: &PgPool, st: &Settings, year: i32) -> ApiResult<String> {
    ensure(db, &st.system_id, &format!("y:{year}"), None, &year.to_string(), None, FolderOpts { inherit: true, keep_versions: None }).await
}

async fn support_folder(db: &PgPool, st: &Settings, year: i32) -> ApiResult<String> {
    let y = year_folder(db, st, year).await?;
    ensure(db, &st.system_id, &format!("y:{year}/support"), Some(&y), &st.support_name, None,
           FolderOpts { inherit: false, keep_versions: Some(true) }).await
}

/// The stage's folder name ("<code> <name>"), from the year's list or the latest earlier one.
async fn stage_name(db: &PgPool, sys: &str, year: i32, source: &str, code: &str, sent: Option<&str>) -> ApiResult<Option<String>> {
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT name FROM layout_stages WHERE system_id = $1 AND source_code = $2 AND code = $3 AND active AND fiscal_year <= $4 ORDER BY fiscal_year DESC LIMIT 1",
    ).bind(sys).bind(source).bind(code).bind(year).fetch_optional(db).await?;
    let name = row.map(|r| r.0).or_else(|| sent.map(str::trim).filter(|n| !n.is_empty()).map(str::to_string));
    Ok(name.map(|n| format!("{code} {n}")))
}

/// Where a file with these hints goes, creating folders on the way. `None`
/// = the layout doesn't apply (no layout, unknown source, or a main-group file
/// without a known organisation): the caller keeps its usual behaviour.
pub async fn place(db: &PgPool, h: &Hint, uploader: Option<&User>) -> ApiResult<Option<Placement>> {
    place_in(db, h, uploader, None).await
}

/// As [`place`], trying the layout of `prefer` (the basket the caller targets) first,
/// then every other basket with the layout on, by the source system sent.
pub async fn place_in(db: &PgPool, h: &Hint, uploader: Option<&User>, prefer: Option<&str>) -> ApiResult<Option<Placement>> {
    if h.is_empty() && uploader.is_none() { return Ok(None); }
    let mut all = all_settings(db).await;
    if let Some(p) = prefer { all.sort_by_key(|st| st.system_id != p); }
    for st in all {
        let own = prefer == Some(st.system_id.as_str());
        if let Some(src) = source_for(db, &st.system_id, h, own).await? { return place_with(db, h, uploader, st, src).await; }
    }
    Ok(None)
}

/// The basket `place_in` would file into, without creating anything.
pub async fn target_basket(db: &PgPool, h: &Hint, prefer: Option<&str>) -> ApiResult<Option<String>> {
    if h.is_empty() { return Ok(None); }
    let mut all = all_settings(db).await;
    if let Some(p) = prefer { all.sort_by_key(|st| st.system_id != p); }
    for st in all {
        let own = prefer == Some(st.system_id.as_str());
        if source_for(db, &st.system_id, h, own).await?.is_some() { return Ok(Some(st.system_id)); }
    }
    Ok(None)
}

async fn place_with(db: &PgPool, h: &Hint, uploader: Option<&User>, st: Settings, src: Source) -> ApiResult<Option<Placement>> {
    let year = h.fiscal_year.filter(|y| (2000..=3000).contains(y)).unwrap_or_else(|| current_year(&st));

    let mut org = match h.org_code.as_deref().filter(|c| !c.trim().is_empty()) {
        Some(c) => org_by_code(db, c).await?,
        None => None,
    };
    if org.is_none() {
        if let Some(u) = uploader {
            let def: Option<String> = sqlx::query_scalar("SELECT default_org_id FROM users WHERE id = $1 AND connector_id IS NULL")
                .bind(&u.id).fetch_optional(db).await?.flatten();
            if let Some(d) = def { org = org_by_id(db, &d).await?; }
        }
    }
    let mut tags = vec![format!("system:{}", src.code), format!("fy:{year}")];
    // The account a source system uploads as needs Edit on the closed folders it files into.
    let mut account: Option<String> = None;
    if let Some(u) = uploader {
        if crate::connectors::is_connector_user(db, &u.id).await { account = Some(format!("user:{}", u.id)); }
    }

    if src.grp == "support" && st.support_enabled {
        let folder = support_folder(db, &st, year).await?;
        if let Some(a) = &account { grant_to(db, &st.system_id, "folder", &folder, a, 2).await?; }
        if let Some(o) = &org { tags.push(format!("org:{}", o.code)); }
        return Ok(Some(Placement { system_id: st.system_id, folder_id: folder, org_id: org.as_ref().map(|o| o.id.clone()), tags, grant_org: org.map(|o| o.id) }));
    }

    let sys = st.system_id.as_str();
    let Some(org) = org else {
        // The source system is known but not the organisation (a back-end or a
        // shared account sent no orgCode): file it under the year anyway, in a
        // closed folder only admins and the uploading account see, never loose
        // in the basket root.
        let y = year_folder(db, &st, year).await?;
        let nf = ensure(db, sys, &format!("y:{year}/o:_none"), Some(&y), &st.unassigned_name(), None, FolderOpts { inherit: false, keep_versions: None }).await?;
        if let Some(a) = &account { grant_to(db, sys, "folder", &nf, a, 2).await?; }
        let mf = ensure(db, sys, &format!("y:{year}/o:_none/main"), Some(&nf), &st.main_name, None, FolderOpts { inherit: true, keep_versions: None }).await?;
        let folder = ensure(db, sys, &format!("y:{year}/o:_none/main/s:{}", src.code), Some(&mf), &src.folder_name, None,
                            FolderOpts { inherit: true, keep_versions: Some(src.keep_versions) }).await?;
        tags.push("org:unassigned".into());
        return Ok(Some(Placement { system_id: st.system_id.clone(), folder_id: folder, org_id: None, tags, grant_org: None }));
    };
    let parent = match &org.parent_id { Some(p) => org_by_id(db, p).await?, None => None };
    let y = year_folder(db, &st, year).await?;
    // Organisation folders are closed to everyone but that organisation (and admins).
    let (under, base) = match &parent {
        Some(p) => {
            let pf = ensure(db, sys, &format!("y:{year}/o:{}", p.code), Some(&y), &p.name, Some(&p.id), FolderOpts { inherit: false, keep_versions: None }).await?;
            grant(db, sys, "folder", &pf, &org.id, 1).await?;
            if let Some(a) = &account { grant_to(db, sys, "folder", &pf, a, 2).await?; }
            (pf, format!("y:{year}/o:{}", p.code))
        }
        None => (y.clone(), format!("y:{year}")),
    };
    let of = ensure(db, sys, &format!("{base}/o:{}", org.code), Some(&under), &org.name, Some(&org.id), FolderOpts { inherit: false, keep_versions: None }).await?;
    grant(db, sys, "folder", &of, &org.id, 2).await?;
    if let Some(a) = &account { grant_to(db, sys, "folder", &of, a, 2).await?; }
    let base = format!("{base}/o:{}", org.code);
    let mf = ensure(db, sys, &format!("{base}/main"), Some(&of), &st.main_name, Some(&org.id), FolderOpts { inherit: true, keep_versions: None }).await?;
    let base = format!("{base}/main");
    let mut folder = ensure(db, sys, &format!("{base}/s:{}", src.code), Some(&mf), &src.folder_name, Some(&org.id),
                            FolderOpts { inherit: true, keep_versions: Some(src.keep_versions) }).await?;
    if let Some(code) = h.stage_code.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        if let Some(name) = stage_name(db, sys, year, &src.code, code, h.stage_name.as_deref()).await? {
            folder = ensure(db, sys, &format!("{base}/s:{}/st:{code}", src.code), Some(&folder), &name, Some(&org.id),
                            FolderOpts { inherit: true, keep_versions: Some(src.keep_versions) }).await?;
            tags.push(format!("stage:{code}"));
        }
    }
    tags.push(format!("org:{}", org.code));
    Ok(Some(Placement { system_id: st.system_id, folder_id: folder, org_id: Some(org.id), tags, grant_org: None }))
}

/// After the file row exists: grant it to the uploading organisation (support folder).
pub async fn after_upload(db: &PgPool, p: &Placement, file_id: &str) -> ApiResult<()> {
    if let Some(o) = &p.grant_org { grant(db, &p.system_id, "file", file_id, o, 1).await?; }
    Ok(())
}

/// Years ahead (current + next) and their support folders.
pub async fn prepare(db: &PgPool) -> ApiResult<usize> {
    let mut n = 0;
    for st in all_settings(db).await { n += prepare_one(db, &st).await?; }
    Ok(n)
}

async fn prepare_one(db: &PgPool, st: &Settings) -> ApiResult<usize> {
    let y = current_year(st);
    if st.support_enabled { for year in [y, y + 1] { support_folder(db, st, year).await?; } }
    Ok(2)
}

/// Rename stage folders whose stage name changed (all years).
pub async fn rename_stages(db: &PgPool, sys: &str) -> ApiResult<u64> {
    let r = sqlx::query(
        r#"UPDATE folders f SET name = left(replace(replace(s.code || ' ' || s.name, '/', U&'\FF0F'), '\', U&'\FF3C'), 200)
             FROM layout_folders l
             JOIN layout_stages s ON s.system_id = l.system_id AND s.active
                  AND l.path_key LIKE 'y:' || s.fiscal_year || '/%/s:' || s.source_code || '/st:' || s.code
            WHERE l.system_id = $1 AND f.id = l.folder_id AND f.deleted_at IS NULL
              AND f.name <> left(replace(replace(s.code || ' ' || s.name, '/', U&'\FF0F'), '\', U&'\FF3C'), 200)"#,
    ).bind(sys).execute(db).await?;
    Ok(r.rows_affected())
}

pub async fn run_worker(state: Arc<AppState>) {
    loop {
        if let Err(e) = prepare(&state.db).await { tracing::warn!("layout: couldn't prepare the year folders: {e:?}"); }
        match refile_unassigned(&state.db).await {
            Ok(0) => {}
            Ok(n) => tracing::info!("layout: filed {n} file(s) from Unassigned organisation"),
            Err(e) => tracing::warn!("layout: couldn't re-file unassigned files: {e:?}"),
        }
        tokio::time::sleep(std::time::Duration::from_secs(600)).await;
    }
}

/// Files that landed in "Unassigned organisation" because the organisation code
/// the source system sent wasn't registered yet: once that organisation exists,
/// move them to the folder they would have got (same year and source system),
/// with the same access for the account that uploaded them.
pub async fn refile_unassigned(db: &PgPool) -> ApiResult<usize> {
    let rows: Vec<(crate::Id, String, Option<String>, String)> = sqlx::query_as(
        r#"SELECT f.id, f.tags, f.created_by, o.org_code
             FROM files f
             JOIN file_origin o ON o.file_id = f.id
             JOIN orgs g ON g.code = trim(o.org_code) AND g.status = 'Active'
            WHERE f.deleted_at IS NULL AND f.tags LIKE '%"org:unassigned"%'
            ORDER BY f.created_at LIMIT 500"#,
    ).fetch_all(db).await?;
    let mut moved = 0;
    for (id, tags, created_by, org_code) in rows {
        let list: Vec<String> = serde_json::from_str(&tags).unwrap_or_default();
        let tag = |k: &str| list.iter().find_map(|t| t.strip_prefix(k).map(str::to_string));
        let Some(source) = tag("system:") else { continue };
        let hint = Hint {
            org_code: Some(org_code),
            source_code: Some(source),
            fiscal_year: tag("fy:").and_then(|y| y.parse().ok()),
            ..Default::default()
        };
        let uploader: Option<User> = match &created_by {
            Some(u) => sqlx::query_as("SELECT * FROM users WHERE id = $1").bind(u).fetch_optional(db).await?,
            None => None,
        };
        let Some(p) = place(db, &hint, uploader.as_ref()).await? else { continue };
        if p.org_id.is_none() { continue; }
        // Keep the tags that aren't about the layout; take the new layout tags.
        let mut new_tags: Vec<String> = list.into_iter()
            .filter(|t| !(t.starts_with("system:") || t.starts_with("fy:") || t.starts_with("org:") || t.starts_with("stage:")))
            .collect();
        new_tags.extend(p.tags.iter().cloned());
        sqlx::query("UPDATE files SET folder_id = $2, org_id = $3, tags = $4 WHERE id = $1")
            .bind(id).bind(&p.folder_id).bind(&p.org_id).bind(serde_json::to_string(&new_tags).unwrap_or_else(|_| "[]".into()))
            .execute(db).await?;
        after_upload(db, &p, &id.to_string()).await?;
        moved += 1;
    }
    Ok(moved)
}

// ── Admin REST ──

#[derive(Debug, Deserialize)]
pub struct StageIn {
    pub source: String,
    pub code: String,
    pub name: String,
    #[serde(default = "yes")]
    pub active: bool,
    #[serde(default)]
    pub sort: i32,
}
fn yes() -> bool { true }

/// GET /api/layout — settings, sources and stages of the layout basket.
pub async fn get(State(s): State<Arc<AppState>>, _: AdminUser) -> ApiResult<Json<Value>> {
    let Some(st) = settings(&s.db).await else { return Ok(Json(json!({ "enabled": false }))) };
    let sources: Vec<(String, String, String, bool, Vec<String>)> = sqlx::query_as(
        "SELECT code, folder_name, grp, keep_versions, path_prefixes FROM layout_sources WHERE system_id = $1 ORDER BY grp, code",
    ).bind(&st.system_id).fetch_all(&s.db).await?;
    let stages: Vec<(i32, String, String, String, bool)> = sqlx::query_as(
        "SELECT fiscal_year, source_code, code, name, active FROM layout_stages WHERE system_id = $1 ORDER BY fiscal_year, source_code, sort, code",
    ).bind(&st.system_id).fetch_all(&s.db).await?;
    Ok(Json(json!({
        "enabled": true, "current_year": current_year(&st), "settings": st,
        "sources": sources.into_iter().map(|r| json!({"code": r.0, "folder_name": r.1, "group": r.2, "keep_versions": r.3, "path_prefixes": r.4})).collect::<Vec<_>>(),
        "stages": stages.into_iter().map(|r| json!({"fiscal_year": r.0, "source": r.1, "code": r.2, "name": r.3, "active": r.4})).collect::<Vec<_>>(),
    })))
}

/// PUT /api/layout/stages/:year — the year's stage list (replaces it); stage
/// folders already made are renamed to match.
pub async fn put_stages(State(s): State<Arc<AppState>>, admin: AdminUser, Path(year): Path<i32>, Json(list): Json<Vec<StageIn>>) -> ApiResult<Json<Value>> {
    let st = settings(&s.db).await.ok_or_else(|| ApiError::BadRequest("No basket has a folder layout.".into()))?;
    stages_for(&s, &admin, &st, year, list).await
}

async fn stages_for(s: &Arc<AppState>, admin: &AdminUser, st: &Settings, year: i32, list: Vec<StageIn>) -> ApiResult<Json<Value>> {
    if !(2000..=3000).contains(&year) { return Err(ApiError::BadRequest("Fiscal year out of range.".into())); }
    let mut tx = s.db.begin().await?;
    sqlx::query("UPDATE layout_stages SET active = false WHERE system_id = $1 AND fiscal_year = $2").bind(&st.system_id).bind(year).execute(&mut *tx).await?;
    for (i, x) in list.iter().enumerate() {
        if x.code.trim().is_empty() || x.name.trim().is_empty() || x.source.trim().is_empty() {
            return Err(ApiError::BadRequest(format!("Row {}: source, code and name are required.", i + 1)));
        }
        sqlx::query(
            "INSERT INTO layout_stages (id, system_id, fiscal_year, source_code, code, name, sort, active) VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
             ON CONFLICT (system_id, fiscal_year, code) DO UPDATE SET source_code = EXCLUDED.source_code, name = EXCLUDED.name, sort = EXCLUDED.sort, active = EXCLUDED.active",
        ).bind(crate::new_id()).bind(&st.system_id).bind(year).bind(x.source.trim()).bind(x.code.trim()).bind(x.name.trim())
         .bind(if x.sort == 0 { i as i32 + 1 } else { x.sort }).bind(x.active).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    let renamed = rename_stages(&s.db, &st.system_id).await?;
    crate::basket::log_activity(&s.db, &admin.0, &format!("stage list {year} updated ({renamed} folders renamed)"), &year.to_string(), "folder", None, &st.system_id).await;
    Ok(Json(json!({ "stages": list.len(), "renamed": renamed })))
}

/// POST /api/layout/prepare — create the year folders now (the worker does it every 10 minutes).
pub async fn post_prepare(State(s): State<Arc<AppState>>, _: AdminUser) -> ApiResult<Json<Value>> {
    let n = prepare(&s.db).await?;
    Ok(Json(json!({ "years": n })))
}

// ── Per-basket settings (Settings › Folder layout) ──

#[derive(Debug, Deserialize)]
pub struct SourceIn {
    pub code: String,
    pub folder_name: String,
    #[serde(default = "main_grp")]
    pub group: String,
    #[serde(default)]
    pub keep_versions: bool,
    #[serde(default)]
    pub path_prefixes: Vec<String>,
}
fn main_grp() -> String { "main".into() }

#[derive(Debug, Deserialize)]
pub struct LayoutIn {
    pub enabled: bool,
    #[serde(default)]
    pub current_year: Option<i32>,
    #[serde(default = "oct")]
    pub fy_start_month: i32,
    #[serde(default)]
    pub year_offset: i32,
    #[serde(default = "main_name")]
    pub main_name: String,
    #[serde(default = "support_name")]
    pub support_name: String,
    #[serde(default = "yes")]
    pub support_enabled: bool,
    #[serde(default)]
    pub sources: Vec<SourceIn>,
}
fn oct() -> i32 { 10 }
fn main_name() -> String { "Main".into() }
fn support_name() -> String { "Support".into() }

async fn basket_json(db: &PgPool, sys: &str) -> ApiResult<Value> {
    let Some((st, on)) = settings_of(db, sys).await? else {
        return Ok(json!({ "enabled": false, "configured": false, "sources": [], "stages": [] }));
    };
    let sources: Vec<(String, String, String, bool, Vec<String>)> = sqlx::query_as(
        "SELECT code, folder_name, grp, keep_versions, path_prefixes FROM layout_sources WHERE system_id = $1 ORDER BY grp, code",
    ).bind(sys).fetch_all(db).await?;
    let stages: Vec<(i32, String, String, String, bool)> = sqlx::query_as(
        "SELECT fiscal_year, source_code, code, name, active FROM layout_stages WHERE system_id = $1 AND active ORDER BY fiscal_year, source_code, sort, code",
    ).bind(sys).fetch_all(db).await?;
    // Another basket already files the same source system: the caller's basket wins for its own connectors only.
    let shared: Vec<(String, String)> = sqlx::query_as(
        "SELECT s.code, y.name FROM layout_sources s JOIN layout_settings l ON l.system_id = s.system_id AND l.enabled JOIN systems y ON y.id = s.system_id AND y.deleted_at IS NULL
          WHERE s.system_id <> $1 AND upper(s.code) IN (SELECT upper(code) FROM layout_sources WHERE system_id = $1)",
    ).bind(sys).fetch_all(db).await?;
    Ok(json!({
        "enabled": on, "configured": true, "current_year": current_year(&st), "settings": st,
        "sources": sources.into_iter().map(|r| json!({"code": r.0, "folder_name": r.1, "group": r.2, "keep_versions": r.3, "path_prefixes": r.4})).collect::<Vec<_>>(),
        "stages": stages.into_iter().map(|r| json!({"fiscal_year": r.0, "source": r.1, "code": r.2, "name": r.3, "active": r.4})).collect::<Vec<_>>(),
        "also_in": shared.into_iter().map(|r| json!({"code": r.0, "basket": r.1})).collect::<Vec<_>>(),
    }))
}

/// GET /api/baskets/:id/layout
pub async fn get_basket(State(s): State<Arc<AppState>>, _: AdminUser, Path(sys): Path<String>) -> ApiResult<Json<Value>> {
    Ok(Json(basket_json(&s.db, &sys).await?))
}

/// PUT /api/baskets/:id/layout — on/off, year numbering, group names and the
/// source systems (replaces the list; a source still holding stages keeps them).
pub async fn put_basket(State(s): State<Arc<AppState>>, admin: AdminUser, Path(sys): Path<String>, Json(b): Json<LayoutIn>) -> ApiResult<Json<Value>> {
    let bad = |m: String| ApiError::BadRequest(m);
    let exists: Option<(String,)> = sqlx::query_as("SELECT id FROM systems WHERE id = $1 AND deleted_at IS NULL").bind(&sys).fetch_optional(&s.db).await?;
    if exists.is_none() { return Err(ApiError::NotFound); }
    if !(1..=12).contains(&b.fy_start_month) { return Err(bad("The fiscal year's first month must be 1-12.".into())); }
    if !(-1000..=1000).contains(&b.year_offset) { return Err(bad("Year offset must be between -1000 and 1000 (543 = Buddhist era).".into())); }
    if let Some(y) = b.current_year { if !(2000..=3000).contains(&y) { return Err(bad("Fixed fiscal year must be between 2000 and 3000.".into())); } }
    if b.main_name.trim().is_empty() { return Err(bad("Main group folder name is required.".into())); }
    if b.support_enabled && b.support_name.trim().is_empty() { return Err(bad("Support group folder name is required while the support folder is on.".into())); }
    if !b.support_enabled {
        if let Some(x) = b.sources.iter().find(|x| x.group == "support") {
            return Err(bad(format!("{} is in the support group. Move it to the main group before turning the support folder off.", x.code.trim())));
        }
    }
    let support_name = if b.support_name.trim().is_empty() { "Support".to_string() } else { b.support_name.trim().to_string() };
    let mut codes = std::collections::HashSet::new();
    for (i, x) in b.sources.iter().enumerate() {
        let c = x.code.trim();
        if c.is_empty() || c.len() > 40 || !c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.') {
            return Err(bad(format!("Row {}: system code may use letters, digits, . - and _ (up to 40).", i + 1)));
        }
        if x.folder_name.trim().is_empty() { return Err(bad(format!("Row {}: folder name is required.", i + 1))); }
        if x.group != "main" && x.group != "support" { return Err(bad(format!("Row {}: group must be main or support.", i + 1))); }
        if !codes.insert(c.to_uppercase()) { return Err(bad(format!("System code {c} is listed twice."))); }
    }
    if b.enabled && b.sources.is_empty() { return Err(bad("Add at least one source system before turning the layout on.".into())); }
    // One system code files into one basket: a code another basket's layout (on) already uses is refused,
    // so a source system's files never have two possible homes.
    if b.enabled {
        let taken: Option<(String, String)> = sqlx::query_as(
            "SELECT s.code, y.name FROM layout_sources s JOIN layout_settings l ON l.system_id = s.system_id AND l.enabled
               JOIN systems y ON y.id = s.system_id AND y.deleted_at IS NULL
              WHERE s.system_id <> $1 AND upper(s.code) = ANY($2) ORDER BY s.code LIMIT 1",
        ).bind(&sys).bind(codes.iter().cloned().collect::<Vec<String>>()).fetch_optional(&s.db).await?;
        if let Some((c, basket)) = taken {
            return Err(bad(format!("System code {c} already files into basket {basket}. A system code can file into one basket only — use another code, or remove it there first.")));
        }
    }
    let mut tx = s.db.begin().await?;
    sqlx::query(
        "INSERT INTO layout_settings (system_id, enabled, current_year, fy_start_month, year_offset, main_name, support_name, support_enabled) VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
         ON CONFLICT (system_id) DO UPDATE SET enabled = EXCLUDED.enabled, current_year = EXCLUDED.current_year, fy_start_month = EXCLUDED.fy_start_month,
             year_offset = EXCLUDED.year_offset, main_name = EXCLUDED.main_name, support_name = EXCLUDED.support_name, support_enabled = EXCLUDED.support_enabled",
    ).bind(&sys).bind(b.enabled).bind(b.current_year).bind(b.fy_start_month).bind(b.year_offset)
     .bind(b.main_name.trim()).bind(&support_name).bind(b.support_enabled).execute(&mut *tx).await?;
    if !b.support_enabled {
        // Empty support folders go to Trash (restorable); one that holds files or folders stays as it is.
        sqlx::query(
            "UPDATE folders f SET deleted_at = now() FROM layout_folders l
              WHERE l.system_id = $1 AND l.path_key ~ '^y:[0-9]+/support$' AND f.id = l.folder_id AND f.deleted_at IS NULL
                AND NOT EXISTS (SELECT 1 FROM files x WHERE x.folder_id = f.id AND x.deleted_at IS NULL)
                AND NOT EXISTS (SELECT 1 FROM folders c WHERE c.parent_id = f.id AND c.deleted_at IS NULL)",
        ).bind(&sys).execute(&mut *tx).await?;
    }
    let keep: Vec<String> = b.sources.iter().map(|x| x.code.trim().to_string()).collect();
    sqlx::query("DELETE FROM layout_sources WHERE system_id = $1 AND NOT (code = ANY($2))").bind(&sys).bind(&keep).execute(&mut *tx).await?;
    for x in &b.sources {
        let prefixes: Vec<String> = x.path_prefixes.iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
        sqlx::query(
            "INSERT INTO layout_sources (id, system_id, code, folder_name, grp, keep_versions, path_prefixes) VALUES ($1,$2,$3,$4,$5,$6,$7)
             ON CONFLICT (system_id, code) DO UPDATE SET folder_name = EXCLUDED.folder_name, grp = EXCLUDED.grp, keep_versions = EXCLUDED.keep_versions, path_prefixes = EXCLUDED.path_prefixes",
        ).bind(crate::new_id()).bind(&sys).bind(x.code.trim()).bind(x.folder_name.trim()).bind(&x.group).bind(x.keep_versions).bind(&prefixes)
         .execute(&mut *tx).await?;
    }
    tx.commit().await?;
    // Source folders already made follow a new folder name.
    sqlx::query(
        r#"UPDATE folders f SET name = left(replace(replace(s.folder_name, '/', U&'\FF0F'), '\', U&'\FF3C'), 200)
             FROM layout_folders l JOIN layout_sources s ON s.system_id = l.system_id AND l.path_key LIKE '%/s:' || s.code
            WHERE l.system_id = $1 AND f.id = l.folder_id AND f.deleted_at IS NULL AND f.name <> left(replace(replace(s.folder_name, '/', U&'\FF0F'), '\', U&'\FF3C'), 200)"#,
    ).bind(&sys).execute(&s.db).await?;
    if b.enabled { if let Some((st, _)) = settings_of(&s.db, &sys).await? { prepare_one(&s.db, &st).await?; } }
    crate::basket::log_activity(&s.db, &admin.0, &format!("folder layout {}", if b.enabled { "saved (on)" } else { "saved (off)" }), &sys, "basket", None, &sys).await;
    Ok(Json(basket_json(&s.db, &sys).await?))
}

/// PUT /api/baskets/:id/layout/stages/:year
pub async fn put_basket_stages(State(s): State<Arc<AppState>>, admin: AdminUser, Path((sys, year)): Path<(String, i32)>, Json(list): Json<Vec<StageIn>>) -> ApiResult<Json<Value>> {
    let st = settings_of(&s.db, &sys).await?.map(|x| x.0).ok_or_else(|| ApiError::BadRequest("Save the folder layout of this basket first.".into()))?;
    stages_for(&s, &admin, &st, year, list).await
}

/// POST /api/baskets/:id/layout/prepare
pub async fn post_basket_prepare(State(s): State<Arc<AppState>>, _: AdminUser, Path(sys): Path<String>) -> ApiResult<Json<Value>> {
    let Some((st, on)) = settings_of(&s.db, &sys).await? else { return Err(ApiError::BadRequest("This basket has no folder layout.".into())) };
    if !on { return Err(ApiError::BadRequest("The folder layout of this basket is off.".into())); }
    Ok(Json(json!({ "years": prepare_one(&s.db, &st).await? })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hint_without_org_or_source_is_empty() {
        assert!(Hint::default().is_empty());
        assert!(!Hint { source_code: Some("X".into()), ..Default::default() }.is_empty());
    }

    #[test]
    fn unregistered_source_files_in_main_group() {
        let s = unregistered_source(" rtneb ").unwrap();
        assert_eq!((s.code.as_str(), s.folder_name.as_str(), s.grp.as_str()), ("RTNEB", "RTNEB", "main"));
        assert!(unregistered_source("").is_none());
        assert!(unregistered_source("a/b").is_none());
        assert!(unregistered_source(&"x".repeat(33)).is_none());
    }

    #[test]
    fn slashes_become_look_alikes() {
        assert_eq!(folder_name("2.1 a / b"), "2.1 a \u{FF0F} b");
        assert_eq!(folder_name(".."), "_");
    }

    #[test]
    fn configured_year_wins() {
        let st = Settings { system_id: "s".into(), current_year: Some(2569), fy_start_month: 10, year_offset: 543, main_name: "M".into(), support_name: "S".into(), support_enabled: true };
        assert_eq!(current_year(&st), 2569);
    }
}
