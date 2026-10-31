use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::Json;
use serde::Deserialize;
use uuid::Uuid;

use crate::api::errors::{ApiError, ApiResult};
use crate::server::AppState;
use crate::transport::{EventType, Payload};

const DEFAULT_TIMEOUT_SECONDS: u64 = 30;
const MAX_TIMEOUT_SECONDS: u64 = 3600;

#[derive(Deserialize)]
pub struct CallBody {
    plugin: String,
    #[serde(default)]
    input: serde_json::Value,
    timeout_seconds: Option<u64>,
}

/// Withdraws a call its caller stopped waiting for, also when the caller hung up: left in
/// the outbox it would still run in Studio, with nobody to see the result.
struct Waiting {
    state: Arc<AppState>,
    request_id: String,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.state.plugin_calls.forget(&self.request_id);
        self.state.studio_outbox.withdraw(|payload| {
            payload.event_type == EventType::PluginCall
                && payload.data.get("request_id").and_then(|v| v.as_str()) == Some(&self.request_id)
        });
    }
}

fn timeout_from(seconds: Option<u64>) -> ApiResult<Duration> {
    match seconds.unwrap_or(DEFAULT_TIMEOUT_SECONDS) {
        s @ 1..=MAX_TIMEOUT_SECONDS => Ok(Duration::from_secs(s)),
        s => Err(ApiError::BadRequest(format!(
            "timeout_seconds must be between 1 and {}, not {}.",
            MAX_TIMEOUT_SECONDS, s
        ))),
    }
}

/// Sends one PLUGIN_CALL and waits for its PLUGIN_RESULT.
async fn ask(
    state: Arc<AppState>,
    mut data: serde_json::Value,
    timeout: Duration,
) -> ApiResult<serde_json::Value> {
    if !state.health_monitor.studio_connected() {
        return Err(ApiError::Unavailable("Studio is not connected.".to_string()));
    }
    let request_id = Uuid::new_v4().to_string();
    data["request_id"] = serde_json::json!(request_id);
    let answer = state.plugin_calls.register(&request_id);
    let _waiting = Waiting { state: state.clone(), request_id };
    state.studio_outbox.push(Payload {
        version: "v1".to_string(),
        event_type: EventType::PluginCall,
        data,
    });
    match tokio::time::timeout(timeout, answer).await {
        Ok(Ok(answer)) => Ok(answer),
        _ => Err(ApiError::Timeout(format!(
            "No answer from Studio within {} s. Studio may be busy, the plugin may not have answered, or sync may be paused.",
            timeout.as_secs()
        ))),
    }
}

fn failure_text(answer: &serde_json::Value) -> String {
    answer
        .get("error")
        .and_then(|e| e.as_str())
        .unwrap_or("unknown error")
        .to_string()
}

/// What a plugin's reply text means under the bridge contract.
fn read_reply(plugin: &str, text: &str) -> ApiResult<serde_json::Value> {
    let broken = || {
        ApiError::PluginFailed(format!(
            "{} did not answer as the bridge asks: JSON with \"ok\": true or false.",
            plugin
        ))
    };
    let reply: serde_json::Value = serde_json::from_str(text).map_err(|_| broken())?;
    match reply.get("ok").and_then(|ok| ok.as_bool()) {
        Some(true) => Ok(reply.get("result").cloned().unwrap_or(serde_json::Value::Null)),
        Some(false) => Err(ApiError::PluginFailed(format!("{}: {}", plugin, failure_text(&reply)))),
        None => Err(broken()),
    }
}

/// Calls another Studio plugin through the bridge and returns its result.
#[utoipa::path(
    post,
    path = "/plugin/call",
    tag = "plugins",
    request_body = serde_json::Value,
    responses(
        (status = 200, description = "{\"result\": what the plugin returned}"),
        (status = 400, description = "No plugin named, or a timeout out of range"),
        (status = 404, description = "No such plugin in the bridge"),
        (status = 502, description = "The plugin failed or broke the bridge contract"),
        (status = 503, description = "Studio is not connected"),
        (status = 504, description = "No answer in time")
    ),
    security(("token" = []))
)]
pub async fn call(
    State(state): State<Arc<AppState>>,
    Json(body): Json<CallBody>,
) -> ApiResult<Json<serde_json::Value>> {
    if body.plugin.is_empty() {
        return Err(ApiError::BadRequest("Name the plugin to call.".to_string()));
    }
    let timeout = timeout_from(body.timeout_seconds)?;
    // As text, so an empty array cannot turn into an empty object in Luau on the way.
    let data = serde_json::json!({
        "action": "call",
        "plugin": body.plugin,
        "input": body.input.to_string(),
    });
    let answer = ask(state, data, timeout).await?;
    match answer.get("status").and_then(|s| s.as_str()) {
        Some("ok") => {
            let text = answer.get("response").and_then(|r| r.as_str()).unwrap_or("");
            let result = read_reply(&body.plugin, text)?;
            Ok(Json(serde_json::json!({ "result": result })))
        }
        Some("no_plugin") => Err(ApiError::NotFound(format!(
            "No plugin called {} is in the bridge. See syncix plugin list.",
            body.plugin
        ))),
        _ => Err(ApiError::PluginFailed(format!("{}: {}", body.plugin, failure_text(&answer)))),
    }
}

/// The plugins that can be called right now.
#[utoipa::path(
    get,
    path = "/plugin/list",
    tag = "plugins",
    params(("timeout_seconds" = Option<u64>, Query, description = "How long to wait for Studio, default 30")),
    responses(
        (status = 200, description = "{\"plugins\": [ids]}"),
        (status = 502, description = "Studio could not read the bridge"),
        (status = 503, description = "Studio is not connected"),
        (status = 504, description = "No answer in time")
    ),
    security(("token" = []))
)]
pub async fn list(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult<Json<serde_json::Value>> {
    let seconds = match params.get("timeout_seconds") {
        Some(text) => Some(text.parse::<u64>().map_err(|_| {
            ApiError::BadRequest("timeout_seconds must be a whole number.".to_string())
        })?),
        None => None,
    };
    let answer = ask(state, serde_json::json!({ "action": "list" }), timeout_from(seconds)?).await?;
    if answer.get("status").and_then(|s| s.as_str()) != Some("ok") {
        return Err(ApiError::PluginFailed(failure_text(&answer)));
    }
    let plugins = answer.get("plugins").cloned().unwrap_or(serde_json::json!([]));
    // An empty Luau table is encoded as an array or an object depending on the path.
    let plugins = if plugins.is_array() { plugins } else { serde_json::json!([]) };
    Ok(Json(serde_json::json!({ "plugins": plugins })))
}
