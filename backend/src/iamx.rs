//! IAMX connector — people signed in to the portal (IAMX / Keycloak) use
//! FileHub with that same sign-in, and get access by what IAMX says about them:
//! their agency, their roles, and the agencies they are responsible for.
//!
//! Set up in Admin › Connectors (one row, `iamx_connector`). Until it is saved
//! there, the older environment variables (`IAMX_JWKS_URL`, `IAMX_JWT_ISSUER`,
//! `IAMX_ALLOWED_CLIENTS`, `EDGE_ADMIN_ROLES`) still apply.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::RwLock;

use crate::auth::AdminUser;
use crate::error::{ApiError, ApiResult};
use crate::AppState;

#[derive(Debug, Clone, Default, Serialize, Deserialize, sqlx::FromRow)]
pub struct Settings {
    pub enabled: bool,
    pub issuer: String,
    pub jwks_url: String,
    pub allowed_clients: Vec<String>,
    pub admin_roles: Vec<String>,
    /// Trust the token the portal gateway forwards (`X-Forwarded-Access-Token`) once its
    /// signature checks out — people signed in to the portal open FileHub without a second sign-in.
    pub trust_gateway: bool,
    /// IAMX's "my data access" endpoint, called with the person's own token.
    pub permissions_url: String,
    /// IAMX roles that may open the web console (empty = everyone). The API is not gated by this.
    #[serde(default)]
    pub console_roles: Vec<String>,
    /// The gateway's sign-in check (oauth2-proxy `/oauth2/auth`), asked with the browser's
    /// cookies; answers with the person's token in `X-Auth-Request-Access-Token`.
    #[serde(default)]
    pub gateway_auth_url: String,
}

fn env_list(k: &str) -> Vec<String> {
    std::env::var(k).unwrap_or_default().split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

fn from_env() -> Settings {
    let jwks = std::env::var("IAMX_JWKS_URL").ok().filter(|v| !v.trim().is_empty())
        .or_else(|| std::env::var("EDGE_JWKS_URL").ok().filter(|v| !v.trim().is_empty())).unwrap_or_default();
    Settings {
        enabled: !jwks.is_empty(),
        issuer: std::env::var("IAMX_JWT_ISSUER").ok().filter(|v| !v.trim().is_empty())
            .or_else(|| std::env::var("EDGE_JWT_ISSUER").ok()).unwrap_or_default(),
        jwks_url: jwks,
        allowed_clients: env_list("IAMX_ALLOWED_CLIENTS"),
        admin_roles: env_list("EDGE_ADMIN_ROLES"),
        trust_gateway: false,
        permissions_url: String::new(),
        console_roles: vec![],
        gateway_auth_url: String::new(),
    }
}

struct Cached { s: Option<Settings>, at: Option<Instant> }
fn cache() -> &'static RwLock<Cached> {
    static C: OnceLock<RwLock<Cached>> = OnceLock::new();
    C.get_or_init(|| RwLock::new(Cached { s: None, at: None }))
}

const COLS: &str = "enabled, issuer, jwks_url, allowed_clients, admin_roles, trust_gateway, permissions_url, console_roles, gateway_auth_url";

/// The connector as saved (or the environment's values before it is), cached for 30 s.
pub async fn settings(db: &sqlx::PgPool) -> Settings {
    {
        let c = cache().read().await;
        if let (Some(s), Some(at)) = (&c.s, c.at) { if at.elapsed() < Duration::from_secs(30) { return s.clone(); } }
    }
    let row: Option<Settings> = sqlx::query_as(&format!("SELECT {COLS} FROM iamx_connector WHERE id = 1"))
        .fetch_optional(db).await.ok().flatten();
    let s = row.unwrap_or_else(from_env);
    let mut c = cache().write().await;
    c.s = Some(s.clone());
    c.at = Some(Instant::now());
    s
}

async fn forget() { let mut c = cache().write().await; c.s = None; c.at = None; }

fn lower(v: &[String]) -> Vec<String> { v.iter().map(|x| x.trim().to_lowercase()).filter(|x| !x.is_empty()).collect() }

/// Claims of an IAMX token that verifies (signature, expiry, issuer) and comes from an allowed client.
/// `Err(Forbidden)` for a good token from a client that isn't allowed.
pub async fn verify(db: &sqlx::PgPool, token: &str) -> Result<Value, ApiError> {
    let st = settings(db).await;
    if !st.enabled || st.jwks_url.trim().is_empty() {
        tracing::warn!("IAMX token refused: the IAMX connector is off");
        return Err(ApiError::Unauthorized);
    }
    let issuer = Some(st.issuer.as_str()).filter(|x| !x.trim().is_empty());
    let Some(claims) = crate::jwks::verify_with_issuer(st.jwks_url.trim(), issuer, token).await else {
        return Err(ApiError::Unauthorized);
    };
    // Any client in the realm can mint a user token, so only the listed ones count.
    let allowed = lower(&st.allowed_clients);
    let azp = claims.get("azp").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
    let aud: Vec<String> = match claims.get("aud") {
        Some(Value::String(a)) => vec![a.to_lowercase()],
        Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str()).map(str::to_lowercase).collect(),
        _ => vec![],
    };
    if allowed.is_empty() || !(allowed.contains(&azp) || aud.iter().any(|a| allowed.contains(a))) {
        tracing::warn!(azp = %azp, "IAMX token refused: client not allowed in the IAMX connector");
        return Err(ApiError::Forbidden);
    }
    Ok(claims)
}

/// Agency codes from IAMX data-access rows: `agency_path` is a dotted/slashed path
/// (or a single code); the last part names the agency.
fn codes_from(v: &Value) -> Vec<String> {
    let rows = v.get("v_user_effective_data_access").and_then(|x| x.as_array()).cloned()
        .or_else(|| v.as_array().cloned()).unwrap_or_default();
    let mut out: Vec<String> = rows.iter()
        .filter_map(|r| r.get("agency_path").or_else(|| r.get("agency_code")).and_then(|x| x.as_str()))
        .filter_map(|p| p.split(['.', '/', '>']).map(str::trim).filter(|s| !s.is_empty()).last().map(str::to_string))
        .collect();
    out.sort(); out.dedup();
    out
}

/// Refresh the agencies this person is responsible for, at most every 10 minutes.
/// IAMX being unreachable keeps what was known before (never widens access).
pub async fn refresh_scope(state: &Arc<AppState>, user_id: &str, token: &str) {
    let st = settings(&state.db).await;
    let url = st.permissions_url.trim().to_string();
    if !st.enabled || url.is_empty() { return; }
    let fresh: Option<bool> = sqlx::query_scalar(
        "SELECT scope_checked_at > now() - interval '10 minutes' FROM users WHERE id = $1",
    ).bind(user_id).fetch_optional(&state.db).await.ok().flatten().flatten();
    if fresh == Some(true) { return; }
    let _ = sqlx::query("UPDATE users SET scope_checked_at = now() WHERE id = $1").bind(user_id).execute(&state.db).await;
    let res = async {
        let r = reqwest::Client::builder().timeout(Duration::from_secs(5)).build().ok()?
            .get(&url).bearer_auth(token).send().await.ok()?;
        if !r.status().is_success() { tracing::warn!(status = %r.status(), "IAMX data access: request failed"); return None; }
        r.json::<Value>().await.ok()
    }.await;
    let Some(v) = res else { return };
    let codes = codes_from(&v);
    // The agencies named, and every agency below them.
    let ids: Vec<String> = sqlx::query_scalar(
        "WITH RECURSIVE t AS (SELECT id FROM orgs WHERE code = ANY($1)
           UNION SELECT o.id FROM orgs o JOIN t ON o.parent_id = t.id) SELECT id FROM t",
    ).bind(&codes).fetch_all(&state.db).await.unwrap_or_default();
    let _ = sqlx::query("UPDATE users SET scope_org_ids = $2 WHERE id = $1").bind(user_id).bind(&ids).execute(&state.db).await;
}

// ── Admin › Connectors › IAMX ──────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct Input {
    pub enabled: bool,
    #[serde(default)] pub issuer: String,
    #[serde(default)] pub jwks_url: String,
    #[serde(default)] pub allowed_clients: Vec<String>,
    #[serde(default)] pub admin_roles: Vec<String>,
    #[serde(default)] pub trust_gateway: bool,
    #[serde(default)] pub permissions_url: String,
    #[serde(default)] pub console_roles: Vec<String>,
    #[serde(default)] pub gateway_auth_url: String,
}

fn clean(v: &[String]) -> Vec<String> {
    let mut o: Vec<String> = v.iter().map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
    o.dedup(); o
}

/// GET /api/admin/iamx-connector
pub async fn get(State(s): State<Arc<AppState>>, _: AdminUser) -> ApiResult<Json<Value>> {
    let saved: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM iamx_connector WHERE id = 1)").fetch_one(&s.db).await?;
    let st = settings(&s.db).await;
    let people: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE iamx_subject IS NOT NULL").fetch_one(&s.db).await?;
    Ok(Json(json!({ "saved": saved, "settings": st, "people": people })))
}

/// PUT /api/admin/iamx-connector
pub async fn put(State(s): State<Arc<AppState>>, _: AdminUser, Json(b): Json<Input>) -> ApiResult<Json<Value>> {
    let bad = |m: &str| ApiError::BadRequest(m.into());
    let url_ok = |u: &str| u.is_empty() || u.starts_with("http://") || u.starts_with("https://");
    if !url_ok(b.jwks_url.trim()) || !url_ok(b.gateway_auth_url.trim()) || !url_ok(b.permissions_url.trim()) || !url_ok(b.issuer.trim()) { return Err(bad("Addresses must start with http:// or https://.")); }
    if b.enabled && b.jwks_url.trim().is_empty() { return Err(bad("Keys address (JWKS) is required while the connector is on.")); }
    if b.enabled && b.issuer.trim().is_empty() { return Err(bad("Issuer is required while the connector is on.")); }
    if b.enabled && clean(&b.allowed_clients).is_empty() { return Err(bad("Add at least one client that may sign people in.")); }
    sqlx::query(
        "INSERT INTO iamx_connector (id, enabled, issuer, jwks_url, allowed_clients, admin_roles, trust_gateway, permissions_url, console_roles, gateway_auth_url, updated_at)
         VALUES (1,$1,$2,$3,$4,$5,$6,$7,$8,$9,now())
         ON CONFLICT (id) DO UPDATE SET enabled=$1, issuer=$2, jwks_url=$3, allowed_clients=$4, admin_roles=$5, trust_gateway=$6, permissions_url=$7, console_roles=$8, gateway_auth_url=$9, updated_at=now()",
    ).bind(b.enabled).bind(b.issuer.trim()).bind(b.jwks_url.trim()).bind(clean(&b.allowed_clients)).bind(clean(&b.admin_roles))
     .bind(b.trust_gateway).bind(b.permissions_url.trim()).bind(clean(&b.console_roles)).bind(b.gateway_auth_url.trim()).execute(&s.db).await?;
    forget().await;
    let st = settings(&s.db).await;
    Ok(Json(json!({ "saved": true, "settings": st })))
}

/// POST /api/admin/iamx-connector/test — can FileHub read IAMX's keys?
pub async fn test(State(s): State<Arc<AppState>>, _: AdminUser) -> ApiResult<Json<Value>> {
    let st = settings(&s.db).await;
    if st.jwks_url.trim().is_empty() { return Ok(Json(json!({ "ok": false, "message": "No keys address (JWKS) yet." }))); }
    let r = async {
        let res = reqwest::Client::builder().timeout(Duration::from_secs(5)).build().ok()?.get(st.jwks_url.trim()).send().await.ok()?;
        let code = res.status().as_u16();
        let v = res.json::<Value>().await.ok();
        Some((code, v))
    }.await;
    Ok(Json(match r {
        Some((200, Some(v))) => {
            let n = v.get("keys").and_then(|k| k.as_array()).map(|a| a.len()).unwrap_or(0);
            if n > 0 { json!({ "ok": true, "message": format!("Connected. IAMX published {n} signing key(s).") }) }
            else { json!({ "ok": false, "message": "The address answered but listed no signing keys." }) }
        }
        Some((code, _)) => json!({ "ok": false, "message": format!("The keys address answered HTTP {code}.") }),
        None => json!({ "ok": false, "message": "Could not reach the keys address." }),
    }))
}

#[cfg(test)]
mod tests {
    use super::codes_from;
    #[test]
    fn agency_codes_from_paths() {
        let v = serde_json::json!({"v_user_effective_data_access":[{"agency_path":"01000.01007"},{"agency_path":"02000"},{"agency_path":"01000.01007"}]});
        assert_eq!(codes_from(&v), vec!["01007".to_string(), "02000".to_string()]);
    }
}

/// GET /api/auth/console — may this person open the web console? 204 yes, 403 no.
/// FileHub's own accounts (with a password) and admins always may; people signed in
/// through IAMX need one of the connector's console roles when any are set.
pub async fn console(State(s): State<Arc<AppState>>, user: crate::auth::AuthUser) -> ApiResult<axum::http::StatusCode> {
    if console_allowed(&s.db, &user.0).await? { Ok(axum::http::StatusCode::NO_CONTENT) } else { Err(ApiError::Forbidden) }
}

pub async fn console_allowed(db: &sqlx::PgPool, u: &crate::auth::User) -> ApiResult<bool> {
    if u.role == "admin" || !u.password_hash.is_empty() { return Ok(true); }
    let need = lower(&settings(db).await.console_roles);
    if need.is_empty() { return Ok(true); }
    let roles: Vec<String> = sqlx::query_scalar("SELECT iamx_roles FROM users WHERE id = $1")
        .bind(&u.id).fetch_optional(db).await?.unwrap_or_default();
    Ok(roles.iter().any(|r| need.contains(&r.to_lowercase())))
}

struct GwCache { m: std::collections::HashMap<String, (Option<String>, Instant)> }
fn gw_cache() -> &'static RwLock<GwCache> {
    static C: OnceLock<RwLock<GwCache>> = OnceLock::new();
    C.get_or_init(|| RwLock::new(GwCache { m: Default::default() }))
}

/// The portal token for this browser, asked from the gateway's sign-in check with the
/// browser's cookies (cached 60 s per cookie set). The token is verified by the caller.
pub async fn gateway_token(db: &sqlx::PgPool, headers: &axum::http::HeaderMap) -> Option<String> {
    let cookie = headers.get(axum::http::header::COOKIE)?.to_str().ok()?.to_string();
    if cookie.trim().is_empty() { return None; }
    let st = settings(db).await;
    let url = st.gateway_auth_url.trim().to_string();
    if !st.enabled || !st.trust_gateway || url.is_empty() { return None; }
    let key = crate::auth::hash_api_key(&cookie);
    {
        let c = gw_cache().read().await;
        if let Some((t, at)) = c.m.get(&key) { if at.elapsed() < Duration::from_secs(60) { return t.clone(); } }
    }
    let tok = async {
        let r = reqwest::Client::builder().timeout(Duration::from_secs(5)).redirect(reqwest::redirect::Policy::none()).build().ok()?
            .get(&url).header(axum::http::header::COOKIE, &cookie).send().await.ok()?;
        if !r.status().is_success() { return None; }
        r.headers().get("x-auth-request-access-token").and_then(|v| v.to_str().ok()).map(str::to_string).filter(|t| !t.is_empty())
    }.await;
    let mut c = gw_cache().write().await;
    if c.m.len() > 5000 { c.m.clear(); }
    c.m.insert(key, (tok.clone(), Instant::now()));
    tok
}
