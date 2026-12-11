use laravel::auth::Authenticate;
use laravel::db;
use laravel::prelude::*;
use serde_json::json;

use crate::http::guards::HeaderUserGuard;
use crate::http::handlers::flash_sales;

pub fn routes(route: &mut Router) {
    route.get("/version", async || Json(json!({ "laravel": laravel::VERSION })));
    route.get("/healthz", healthz);

    route
        .prefix("/v1")
        .middleware(Authenticate::via::<HeaderUserGuard>())
        .group(|route| {
            route.get("/flash-sales", flash_sales::index);
        });

    route.fallback(async || laravel::abort(404));
}

async fn healthz() -> laravel::Result<Json<serde_json::Value>> {
    db::query!("SELECT 1").statement().await?;

    Ok(Json(json!({ "status": "ok", "db": "ok" })))
}
