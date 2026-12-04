//! Storage watch: free disk space under the storage root and room left in the
//! workspace's storage limit. When either falls below the alert percentage
//! (workspace setting `storage_alert_percent`, default 20) every admin gets a
//! notification, at most once a day. Checked hourly and on demand.

use std::sync::Arc;

use axum::{extract::State, Json};
use serde_json::{json, Value};
use sqlx::PgPool;

use crate::auth::AdminUser;
use crate::error::ApiResult;
use crate::state::AppState;

/// (total, free) bytes of the file system holding `path`.
fn disk(path: &str) -> Option<(u64, u64)> {
    let c = std::ffi::CString::new(path).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 { return None; }
    let f = st.f_frsize as u64;
    Some((st.f_blocks as u64 * f, st.f_bavail as u64 * f))
}

/// (total, free) bytes of the disk holding the file store.
pub fn disk_of_storage() -> Option<(u64, u64)> { disk(&root()) }

fn root() -> String {
    std::env::var("STORAGE_ROOT").unwrap_or_else(|_| "./storage".into())
}

async fn cfg_i64(db: &PgPool, key: &str) -> Option<i64> {
    sqlx::query_scalar::<_, String>("SELECT value FROM workspace_config WHERE key = $1").bind(key)
        .fetch_optional(db).await.ok().flatten().and_then(|v| v.trim().parse::<f64>().ok()).map(|v| v as i64)
}

/// Current numbers; with `notify`, tell the admins when space is low (once a day unless `force`).
pub async fn check(db: &PgPool, notify: bool, force: bool) -> ApiResult<Value> {
    let pct = cfg_i64(db, "storage_alert_percent").await.filter(|p| (1..=99).contains(p)).unwrap_or(20);
    let used: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(size_bytes), 0)::bigint FROM files WHERE deleted_at IS NULL").fetch_one(db).await?;
    let cap = cfg_i64(db, "storage_quota_bytes").await.unwrap_or(0).max(0);
    let (dtotal, dfree) = disk(&root()).unwrap_or((0, 0));
    let disk_free_pct = if dtotal > 0 { (dfree as f64 * 100.0 / dtotal as f64) as i64 } else { 100 };
    let ws_free_pct = if cap > 0 { (((cap - used).max(0)) as f64 * 100.0 / cap as f64) as i64 } else { 100 };
    let low_disk = dtotal > 0 && disk_free_pct < pct;
    let low_ws = cap > 0 && ws_free_pct < pct;
    let mut notified = 0u64;
    if notify && (low_disk || low_ws) {
        let recent: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM notifications WHERE kind = 'storage_low' AND created_at > now() - interval '1 day')").fetch_one(db).await?;
        if force || !recent {
            let gb = |b: i64| format!("{:.1} GB", b as f64 / 1073741824.0);
            let body = if low_disk {
                format!("Disk space left: {}% ({} of {} free). Alert below {}%.", disk_free_pct, gb(dfree as i64), gb(dtotal as i64), pct)
            } else {
                format!("Workspace storage left: {}% ({} of {} used). Alert below {}%.", ws_free_pct, gb(used), gb(cap), pct)
            };
            notified = sqlx::query(
                "INSERT INTO notifications (id, user_id, kind, title, body, link)
                 SELECT fh_cuid(), id, 'storage_low', 'Storage is running low', $1, '/admin?tab=settings' FROM users WHERE role = 'admin' AND status = 'active' AND connector_id IS NULL",
            ).bind(&body).execute(db).await?.rows_affected();
        }
    }
    Ok(json!({
        "alert_percent": pct, "used_bytes": used, "workspace_limit_bytes": cap, "workspace_free_percent": if cap > 0 { Some(ws_free_pct) } else { None },
        "disk_total_bytes": dtotal, "disk_free_bytes": dfree, "disk_free_percent": if dtotal > 0 { Some(disk_free_pct) } else { None },
        "low": low_disk || low_ws, "admins_notified": notified,
    }))
}

/// GET /api/admin/storage — numbers only.
pub async fn get(State(s): State<Arc<AppState>>, _: AdminUser) -> ApiResult<Json<Value>> {
    Ok(Json(check(&s.db, false, false).await?))
}

/// POST /api/admin/storage/check — check now and notify the admins if space is low.
pub async fn post_check(State(s): State<Arc<AppState>>, _: AdminUser) -> ApiResult<Json<Value>> {
    Ok(Json(check(&s.db, true, true).await?))
}

pub async fn run_worker(state: Arc<AppState>) {
    loop {
        if let Err(e) = check(&state.db, true, false).await { tracing::warn!("storage watch: {e:?}"); }
        tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
    }
}
