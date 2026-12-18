use laravel::auth::Authenticated;
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use laravel::validation::InvalidInput;
use serde::Serialize;
use serde_json::Value;

use crate::http::guards::AuthUser;
use crate::models::{FlashSaleOrder, OrderStatus};
use crate::services::{CheckoutInput, CheckoutOutcome, CheckoutService};
use crate::support::{IdempotencyKey, Rupiah};

#[derive(Debug, Serialize)]
pub struct CheckoutOrderResource {
    pub order_id: Uuid,
    pub status: OrderStatus,
    pub quantity: i16,
    pub total_amount: Rupiah,
    pub expires_at: Timestamp,
}

#[derive(Debug, Serialize)]
pub struct CheckoutResponse {
    pub data: CheckoutOrderResource,
}

impl From<FlashSaleOrder> for CheckoutResponse {
    fn from(order: FlashSaleOrder) -> Self {
        Self {
            data: CheckoutOrderResource {
                order_id: order.id,
                status: order.status,
                quantity: order.quantity,
                total_amount: order.total_amount,
                expires_at: order.expires_at,
            },
        }
    }
}

pub async fn store(Authenticated(user): Authenticated<AuthUser>, request: Request) -> laravel::Result<Response> {
    let key = IdempotencyKey::from_request(&request)?;

    reject_non_integer_json_fields(&request)?;

    let input: CheckoutInput = request.validate().await?;
    let outcome = CheckoutService::checkout(user, key, input).await?;

    let response = match outcome {
        CheckoutOutcome::Created(order) => (StatusCode::CREATED, Json(CheckoutResponse::from(order))).into_response(),
        CheckoutOutcome::Replayed(order) => (StatusCode::OK, Json(CheckoutResponse::from(order)))
            .into_response()
            .with_header("Idempotent-Replayed", "true"),
    };

    Ok(response)
}

// Laravel's form-friendly decoder coerces numeric strings like `"1"` into integers;
// reject stringified numbers on JSON API bodies so strict integer types hold...
fn reject_non_integer_json_fields(request: &Request) -> laravel::Result<()> {
    let Some(content) = request.content() else {
        return Ok(());
    };

    let Ok(text) = std::str::from_utf8(content) else {
        return Err(InvalidInput::new()
            .with("body", "The request body must be valid UTF-8 JSON.")
            .into());
    };

    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(());
    }

    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed) else {
        return Err(InvalidInput::new()
            .with("body", "The request body must be a JSON object.")
            .into());
    };

    let mut errors = InvalidInput::new();

    for field in ["flash_sale_item_id", "quantity"] {
        if let Some(value) = map.get(field)
            && !value.is_i64()
        {
            errors.add(field, format!("The {field} field must be an integer."));
        }
    }

    if !errors.is_empty() {
        return Err(errors.into());
    }

    Ok(())
}
