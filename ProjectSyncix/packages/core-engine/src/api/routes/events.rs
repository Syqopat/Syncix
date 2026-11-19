use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::Json;

use crate::api::errors::{ApiError, ApiResult};
use crate::server::AppState;

const MAX_WAIT_SECONDS: u64 = 60;

/// The changes after `since`, waiting up to `wait` seconds for one. Without `since`, only
/// the number to start from: a new watcher does not want the past.
#[utoipa::path(
    get,
    path = "/events",
    tag = "model",
    params(
        ("since" = Option<u64>, Query, description = "The last number seen; omit to get the current one"),
        ("wait" = Option<u64>, Query, description = "Seconds to wait for a change, up to 60, default 25")
    ),
    responses((status = 200, description = "{\"latest\": n, \"events\": [{\"seq\": n, \"event\": {...}}]}")),
    security(("token" = []))
)]
pub async fn after(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult<Json<serde_json::Value>> {
    let number = |key: &str| -> ApiResult<Option<u64>> {
        params
            .get(key)
            .map(|v| v.parse::<u64>().map_err(|_| ApiError::BadRequest(format!("{} must be a whole number.", key))))
            .transpose()
    };
    let Some(since) = number("since")? else {
        return Ok(Json(serde_json::json!({ "latest": state.events.latest(), "events": [] })));
    };
    let wait = Duration::from_secs(number("wait")?.unwrap_or(25).min(MAX_WAIT_SECONDS));
    let events = state.events.wait_after(since, wait).await;
    Ok(Json(serde_json::json!({ "latest": state.events.latest(), "events": events })))
}
