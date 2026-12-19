use laravel::auth::Authenticated;
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use laravel::validation::InvalidInput;
use serde::Serialize;

use crate::http::guards::AuthUser;
use crate::models::{FlashSaleOrder, OrderStatus};
use crate::services::{PayInput, PaymentService};
use crate::support::Rupiah;

#[derive(Debug, Serialize)]
pub struct PaymentOrderResource {
    pub order_id: Uuid,
    pub status: OrderStatus,
    pub quantity: i16,
    pub total_amount: Rupiah,
    pub payment_ref: Option<String>,
    pub paid_at: Option<Timestamp>,
    pub expires_at: Timestamp,
}

#[derive(Debug, Serialize)]
pub struct PaymentResponse {
    pub data: PaymentOrderResource,
}

impl From<FlashSaleOrder> for PaymentResponse {
    fn from(order: FlashSaleOrder) -> Self {
        Self {
            data: PaymentOrderResource {
                order_id: order.id,
                status: order.status,
                quantity: order.quantity,
                total_amount: order.total_amount,
                payment_ref: order.payment_ref,
                paid_at: order.paid_at,
                expires_at: order.expires_at,
            },
        }
    }
}

pub async fn store(
    Authenticated(user): Authenticated<AuthUser>,
    Params(raw_order_id): Params<String>,
    request: Request,
) -> laravel::Result<Json<PaymentResponse>> {
    let Ok(order_id) = raw_order_id.parse::<Uuid>() else {
        return Err(InvalidInput::new()
            .with("order_id", "The order_id parameter must be a valid UUID.")
            .into());
    };

    let input: PayInput = request.validate().await?;
    let order = PaymentService::pay(user, order_id, input).await?;

    Ok(Json(PaymentResponse::from(order)))
}
