use laravel::db;
use laravel::str::Uuid;

use crate::models::{FlashSaleOrder, OrderStatus};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpireOutcome {
    Expired { restocked: i16 },
    Skipped(OrderStatus),
    NotFound,
}

#[derive(Debug, db::FromRow)]
struct ExpiredOrderRow {
    flash_sale_item_id: i64,
    quantity: i16,
}

pub struct ExpiryService;

impl ExpiryService {
    pub async fn expire(order_id: Uuid) -> laravel::Result<ExpireOutcome> {
        db::transaction(async |tx| {
            let expired = db::query!(
                tx,
                "UPDATE flash_sale_orders
                    SET status = 'EXPIRED',
                        expired_at = timezone('UTC', now()),
                        updated_at = timezone('UTC', now())
                  WHERE id = {order_id}
                    AND status = 'PENDING'
                    AND expires_at <= timezone('UTC', now())
                 RETURNING flash_sale_item_id, quantity"
            )
            .update_returning_as::<ExpiredOrderRow>()
            .await?;

            if let Some(row) = expired {
                let item_id = row.flash_sale_item_id;
                let quantity = row.quantity;

                db::query!(
                    tx,
                    "UPDATE flash_sale_items
                        SET available_stock = available_stock + {quantity},
                            updated_at = timezone('UTC', now())
                      WHERE id = {item_id}"
                )
                .update()
                .await?;

                return Ok(ExpireOutcome::Expired { restocked: quantity });
            }

            let outcome = match FlashSaleOrder::find(order_id).await? {
                Some(order) => ExpireOutcome::Skipped(order.status),
                None => ExpireOutcome::NotFound,
            };

            Ok(outcome)
        })
        .await
    }
}
