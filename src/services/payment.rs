use std::time::Instant;

use laravel::db;
use laravel::str::Uuid;

use crate::http::guards::AuthUser;
use crate::models::{FlashSaleOrder, OrderStatus};
use crate::support::FlashSaleError;

#[laravel::input]
#[validate(authenticated)]
#[serde(deny_unknown_fields)]
pub struct PayInput {
    #[validate(required, min_length(8), max_length(64), ascii, alpha_dash)]
    pub payment_ref: String,
}

pub struct PaymentService;

impl PaymentService {
    pub async fn pay(user: AuthUser, order_id: Uuid, input: PayInput) -> laravel::Result<FlashSaleOrder> {
        let started = Instant::now();
        let user_id = user.id;
        let payment_ref = input.payment_ref.as_str();

        let updated = match db::query!(
            "UPDATE flash_sale_orders
                SET status = 'PAID',
                    paid_at = timezone('UTC', now()),
                    updated_at = timezone('UTC', now()),
                    payment_ref = {payment_ref}
              WHERE id = {order_id}
                AND user_id = {user_id}
                AND status = 'PENDING'
                AND expires_at > timezone('UTC', now())
             RETURNING *"
        )
        .update_returning_as::<FlashSaleOrder>()
        .await
        {
            Ok(row) => row,
            Err(error) if db::is_unique_violation(&error) => {
                tracing::info!(
                    order_id = %order_id,
                    user_id,
                    outcome = FlashSaleError::PaymentRefConflict.code(),
                    latency_ms = started.elapsed().as_millis(),
                    "Flash sale payment rejected"
                );
                return Err(FlashSaleError::PaymentRefConflict.into());
            }
            Err(error) => return Err(error),
        };

        if let Some(order) = updated {
            tracing::info!(
                order_id = %order.id,
                user_id,
                outcome = "paid",
                latency_ms = started.elapsed().as_millis(),
                "Flash sale payment confirmed"
            );
            return Ok(order);
        }

        let Some(existing) = FlashSaleOrder::query()
            .filter(FlashSaleOrder::id.eq(order_id) & FlashSaleOrder::user_id.eq(user_id))
            .first()
            .await?
        else {
            return Err(FlashSaleError::OrderNotFound.into());
        };

        let result: laravel::Result<FlashSaleOrder> = if !existing.status.can_transition_to(OrderStatus::Paid) {
            match existing.status {
                OrderStatus::Paid if existing.payment_ref.as_deref() == Some(payment_ref) => Ok(existing),
                OrderStatus::Paid => Err(FlashSaleError::OrderAlreadyPaid.into()),
                OrderStatus::Expired => Err(FlashSaleError::OrderExpired.into()),
                OrderStatus::Pending => Err(FlashSaleError::OrderExpired.into()),
            }
        } else {
            // Still PENDING in DB, so the conditional UPDATE failed because expires_at <= now()...
            Err(FlashSaleError::OrderExpired.into())
        };

        let latency_ms = started.elapsed().as_millis();
        match &result {
            Ok(order) => {
                tracing::info!(
                    order_id = %order.id,
                    user_id,
                    outcome = "paid_idempotent",
                    latency_ms,
                    "Flash sale payment replayed"
                );
            }
            Err(error) => {
                let outcome = error
                    .downcast_ref::<FlashSaleError>()
                    .map_or("error", FlashSaleError::code);
                tracing::info!(
                    order_id = %order_id,
                    user_id,
                    outcome,
                    latency_ms,
                    "Flash sale payment rejected"
                );
            }
        }

        result
    }
}
