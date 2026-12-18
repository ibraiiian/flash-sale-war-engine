mod handle_inertia_requests;

use laravel::http::{Next, middleware};
use laravel::prelude::*;
use laravel::validation::InvalidInput;

use crate::support::FlashSaleError;

pub use handle_inertia_requests::HandleInertiaRequests;

#[middleware]
pub async fn example_middleware(request: Request, next: Next) -> Response {
    next.run(request).await
}

#[middleware]
pub async fn require_json(mut request: Request, next: Next) -> laravel::Result<Response> {
    let is_json = request.header("content-type").is_some_and(|raw| {
        let media_type = raw.split(';').next().unwrap_or("").trim();

        media_type.eq_ignore_ascii_case("application/json")
            || media_type
                .rsplit_once('+')
                .is_some_and(|(_, suffix)| suffix.eq_ignore_ascii_case("json"))
    });

    if !is_json {
        return Err(FlashSaleError::UnsupportedMediaType.into());
    }

    if let Err(error) = request.load_input().await {
        if error.status() == StatusCode::BAD_REQUEST {
            return Err(InvalidInput::new()
                .with("body", "The request body must be valid JSON.")
                .into());
        }

        return Err(error);
    }

    Ok(next.run(request).await)
}
