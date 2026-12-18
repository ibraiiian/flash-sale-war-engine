use laravel::db::sqlx;
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::*;
use laravel::validation::InvalidInput;
use laravel::{Application, inertia, model};
use serde_json::json;

use crate::http::middleware::{HandleInertiaRequests, example_middleware};
use crate::models::User;
use crate::routes;
use crate::support::FlashSaleError;

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(laravel::db::migrations!("database/migrations"))
        .with_schema(laravel::db::schema!("database/schema"))
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_routing(|routing, _| {
            routing
                .web(routes::web::routes)
                .api(routes::api::routes)
                .channels(routes::channels::routes)
                .health("/up");
        })
        .with_errors(|errors, _| {
            errors.render(|error: &FlashSaleError, _request, status| {
                let body = json!({ "error": { "code": error.code(), "message": error.to_string() } });

                Some((status, Json(body)).into_response())
            });

            errors.render(|error: &InvalidInput, request, status| {
                if !request.wants_json() && !request.path().starts_with("/api/") {
                    return None;
                }

                let body = json!({
                    "error": {
                        "code": "VALIDATION_FAILED",
                        "message": error.to_string(),
                        "details": error.errors(),
                    }
                });

                Some((status, Json(body)).into_response())
            });

            errors.render(|error: &sqlx::Error, _request, _status| {
                if !matches!(error, sqlx::Error::PoolTimedOut) {
                    return None;
                }

                let busy = FlashSaleError::ServiceBusy;
                let body = json!({ "error": { "code": busy.code(), "message": busy.to_string() } });

                Some((StatusCode::SERVICE_UNAVAILABLE, Json(body)).into_response())
            });
        })
        .with_middleware(|middleware, _| {
            middleware.web(|web| {
                web.append(inertia::middleware(HandleInertiaRequests))
                    .append(example_middleware);
            });
        })
}

pub fn create() -> Application {
    configure().create()
}
