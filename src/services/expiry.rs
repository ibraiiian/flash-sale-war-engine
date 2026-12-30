use laravel::db;
use laravel::str::Uuid;

use crate::models::{FlashSaleOrder, OrderStatus};

const SWEEP_BATCH: u64 = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpireOutcome {
    Expired { restocked: i16 },
    Skipped(OrderStatus),
    NotFound,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SweepSummary {
    pub expired: usize,
    pub skipped: usize,
    pub failed: usize,
}

#[derive(Debug, db::FromRow)]
struct ExpiredOrderRow {
    flash_sale_item_id: i64,
    quantity: i16,
    overdue_ms: i64,
}

pub struct ExpiryService;

impl ExpiryService {
    pub async fn expire(order_id: Uuid) -> laravel::Result<ExpireOutcome> {
        let result = Self::run_expire_tx(order_id).await;

        match &result {
            Ok((ExpireOutcome::Expired { restocked }, overdue_ms)) => {
                tracing::info!(
                    order_id = %order_id,
                    outcome = "expired",
                    restocked,
                    overdue_ms,
                    "Flash sale order expired and restocked"
                );
            }
            Ok((ExpireOutcome::Skipped(status), _)) => {
                tracing::info!(
                    order_id = %order_id,
                    outcome = "skipped",
                    status = ?status,
                    restocked = 0,
                    "Flash sale order expiry skipped"
                );
            }
            Ok((ExpireOutcome::NotFound, _)) => {
                tracing::warn!(
                    order_id = %order_id,
                    outcome = "not_found",
                    restocked = 0,
                    "Flash sale order to expire no longer exists"
                );
            }
            Err(error) if db::is_check_violation(error) => {
                tracing::error!(
                    order_id = %order_id,
                    outcome = "restock_rejected",
                    error = %error,
                    "BUG: restocking this order would break the stock constraint"
                );
            }
            Err(error) => {
                tracing::warn!(
                    order_id = %order_id,
                    outcome = "error",
                    error = %error,
                    "Flash sale order expiry failed and will be retried"
                );
            }
        }

        result.map(|(outcome, _)| outcome)
    }

    /// Expire every overdue `PENDING` order the workflows have not reached.
    ///
    /// Row locks are only held while a batch is claimed, never across the restocks, so a large sweep
    /// does not block checkouts on a hot item. An order taken by a worker in between is skipped by `expire`.
    pub async fn expire_stale() -> laravel::Result<SweepSummary> {
        let mut summary = SweepSummary::default();
        let mut after = Uuid::nil();

        loop {
            let batch = Self::claim_stale_batch(after).await?;
            let Some(last) = batch.last() else {
                return Ok(summary);
            };
            after = *last;

            for order_id in batch {
                match Self::expire(order_id).await {
                    Ok(ExpireOutcome::Expired { .. }) => summary.expired += 1,
                    Ok(_) => summary.skipped += 1,
                    Err(_) => summary.failed += 1,
                }
            }
        }
    }

    /// Whole seconds until a `PENDING` order is due on the database clock, rounded up to at least one.
    pub async fn seconds_until_due(order_id: Uuid) -> laravel::Result<i64> {
        let seconds = db::query!(
            "SELECT GREATEST(1, CEIL(EXTRACT(EPOCH FROM expires_at - timezone('UTC', now()))))::bigint
             FROM flash_sale_orders
             WHERE id = {order_id}"
        )
        .scalar::<i64>()
        .await?;

        Ok(seconds.unwrap_or(1))
    }

    async fn claim_stale_batch(after: Uuid) -> laravel::Result<Vec<Uuid>> {
        db::transaction(async |_| {
            FlashSaleOrder::query()
                .filter(
                    FlashSaleOrder::status.eq(OrderStatus::Pending)
                        & FlashSaleOrder::id.gt(after)
                        & db::raw!("expires_at <= timezone('UTC', now())"),
                )
                .order_by(FlashSaleOrder::id)
                .limit(SWEEP_BATCH)
                .lock_for_update()
                .skip_locked()
                .pluck(FlashSaleOrder::id)
                .await
        })
        .await
    }

    async fn run_expire_tx(order_id: Uuid) -> laravel::Result<(ExpireOutcome, i64)> {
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
                 RETURNING flash_sale_item_id,
                           quantity,
                           (EXTRACT(EPOCH FROM timezone('UTC', now()) - expires_at) * 1000)::bigint AS overdue_ms"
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

                return Ok((ExpireOutcome::Expired { restocked: quantity }, row.overdue_ms));
            }

            let outcome = match FlashSaleOrder::find(order_id).await? {
                Some(order) => ExpireOutcome::Skipped(order.status),
                None => ExpireOutcome::NotFound,
            };

            Ok((outcome, 0))
        })
        .await
    }
}
