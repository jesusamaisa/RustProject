//! `POST /mcp`: MCP'nin JSON-RPC iletilerinin küçük bir alt kümesi.

use std::sync::Arc;

use axum::error_handling::HandleErrorLayer;
use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use tower::ServiceBuilder;
use tower::limit::GlobalConcurrencyLimitLayer;
use tower::load_shed::LoadShedLayer;

use crate::guard::{Guard, Refusal};

#[derive(Deserialize)]
struct Request {
    jsonrpc: String,
    /// Yoksa bu bir bildirimdir.
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

pub fn router(guard: Arc<Guard>, max_in_flight: usize) -> Router {
    // Sınır aşılınca sıraya almak yerine hemen 503 döner.
    let shed = ServiceBuilder::new()
        .layer(HandleErrorLayer::new(|_| async {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "eşzamanlı istek sınırı aşıldı",
            )
        }))
        .layer(LoadShedLayer::new())
        .layer(GlobalConcurrencyLimitLayer::new(max_in_flight));
    Router::new()
        .route("/mcp", post(rpc).layer(shed))
        .route("/healthz", get(|| async { "ok" }))
        .layer(DefaultBodyLimit::max(1 << 20))
        .with_state(guard)
}

fn error(id: &Value, code: i32, message: &str, reason: &str) -> Response {
    Json(json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": code, "message": message, "data": {"reason": reason}},
    }))
    .into_response()
}

async fn rpc(
    State(guard): State<Arc<Guard>>,
    headers: HeaderMap,
    body: Result<Json<Request>, JsonRejection>,
) -> Response {
    // Kimlik, gövde ayrıştırma sonucundan önce denetlenir.
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok()?.strip_prefix("Bearer "));
    let Some(agent) = token.and_then(|t| guard.authenticate(t)) else {
        return (StatusCode::UNAUTHORIZED, "geçersiz belirteç").into_response();
    };
    let req = match body {
        Ok(Json(r)) if r.jsonrpc == "2.0" => r,
        Ok(_) => {
            return error(
                &Value::Null,
                -32600,
                "`jsonrpc` 2.0 olmalı",
                "invalid_request",
            );
        }
        Err(e) if e.status() == StatusCode::PAYLOAD_TOO_LARGE => return e.into_response(),
        Err(e) => return error(&Value::Null, -32600, &e.body_text(), "invalid_request"),
    };
    let Some(id) = req.id else {
        return StatusCode::ACCEPTED.into_response();
    };
    let result = match req.method.as_str() {
        "initialize" => json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "mcp-guard", "version": env!("CARGO_PKG_VERSION")},
        }),
        "ping" => json!({}),
        "tools/list" => json!({"tools": guard.list_tools(agent)}),
        "tools/call" => {
            let mut p = req.params;
            let Some(tool) = p["name"].as_str().map(String::from) else {
                return error(&id, -32602, "`params.name` gerekli", "invalid_params");
            };
            let args = match p["arguments"].take() {
                Value::Null => json!({}),
                a => a,
            };
            let key = match headers.get("idempotency-key").map(|k| k.to_str()) {
                Some(Err(_)) => {
                    return error(
                        &id,
                        -32602,
                        "anahtar ASCII olmalı",
                        "invalid_idempotency_key",
                    );
                }
                k => k.and_then(Result::ok).map(String::from),
            };
            match guard.call(agent, &tool, args, key).await {
                Ok(v) => v,
                Err(Refusal { reason, message }) => return error(&id, -32000, &message, reason),
            }
        }
        _ => return error(&id, -32601, "desteklenmeyen yöntem", "method_not_found"),
    };
    Json(json!({"jsonrpc": "2.0", "id": id, "result": result})).into_response()
}
