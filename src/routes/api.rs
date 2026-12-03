use laravel::db;
use laravel::prelude::*;
use serde_json::json;

pub fn routes(route: &mut Router) {
    route.get("/version", async || Json(json!({ "laravel": laravel::VERSION })));
    route.get("/healthz", healthz);

    route.fallback(async || laravel::abort(404));
}

async fn healthz() -> laravel::Result<Json<serde_json::Value>> {
    db::query!("SELECT 1").statement().await?;

    Ok(Json(json!({ "status": "ok", "db": "ok" })))
}
