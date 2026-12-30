use std::time::Instant;

use laravel::db::{self, sqlx};
use laravel::validation::InvalidInput;

use crate::config::flash_sale::FlashSaleConfig;
use crate::http::guards::AuthUser;
use crate::models::{FlashSaleOrder, OrderStatus};
use crate::support::{FlashSaleError, IdempotencyKey, Rupiah, canonical_checkout_hash};
use crate::workflows::ExpireOrderWorkflow;

const ACTIVE_USER_ITEM_INDEX: &str = "flash_sale_orders_active_user_item_unique";

#[laravel::input]
#[validate(authenticated)]
#[serde(deny_unknown_fields)]
pub struct CheckoutInput {
    #[validate(required, min_value(1))]
    pub flash_sale_item_id: i64,
    #[validate(required, min_value(1), max_value(10))]
    pub quantity: i16,
}

#[derive(Debug)]
pub enum CheckoutOutcome {
    Created(FlashSaleOrder),
    Replayed(FlashSaleOrder),
}

#[derive(Debug, thiserror::Error)]
enum TxAbort {
    #[error("stock deduction returned zero rows")]
    DeductionFailed,
    #[error("active order unique constraint conflicted")]
    ActiveOrderConflict,
}

#[derive(Debug, db::FromRow)]
struct ItemMeta {
    flash_price: Rupiah,
    max_qty_per_user: i16,
    is_active: bool,
    in_stock: bool,
    has_order: bool,
}

#[derive(Debug, db::FromRow)]
struct DeductedStock {
    flash_price: Rupiah,
    #[allow(dead_code)]
    available_stock: i32,
}

pub struct CheckoutService;

impl CheckoutService {
    pub async fn checkout(
        user: AuthUser,
        key: IdempotencyKey,
        input: CheckoutInput,
    ) -> laravel::Result<CheckoutOutcome> {
        let started = Instant::now();
        let request_hash = canonical_checkout_hash(input.flash_sale_item_id, input.quantity);
        let ttl_seconds =
            i64::try_from(laravel::config().section::<FlashSaleConfig>().payment_ttl.as_secs()).unwrap_or(300);

        let result = Self::run_checkout_tx(user, &key, &input, &request_hash, ttl_seconds).await;

        let final_result = match result {
            Ok(outcome) => Ok(outcome),
            Err(error) => match error.downcast_ref::<TxAbort>() {
                Some(TxAbort::DeductionFailed) => Err(classify_deduction_failure(input.flash_sale_item_id).await),
                Some(TxAbort::ActiveOrderConflict) => {
                    if let Some(existing) = find_order_by_key(user.id, key.as_str()).await? {
                        resolve_existing_order(existing, &request_hash)
                    } else {
                        Err(FlashSaleError::AlreadyOrdered.into())
                    }
                }
                None if error.is::<db::AfterCommitError>() => {
                    // The order is committed and holds stock, and the sweeper expires it without a workflow...
                    tracing::error!(
                        user_id = user.id,
                        idempotency_key = key.as_str(),
                        error = %error,
                        "Flash sale expiry workflow could not start"
                    );
                    find_order_by_key(user.id, key.as_str())
                        .await?
                        .map(CheckoutOutcome::Created)
                        .ok_or(error)
                }
                None => Err(error),
            },
        };

        let latency_ms = started.elapsed().as_millis();
        match &final_result {
            Ok(CheckoutOutcome::Created(order)) => {
                tracing::info!(
                    order_id = %order.id,
                    user_id = user.id,
                    idempotency_key = key.as_str(),
                    outcome = "created",
                    latency_ms,
                    "Flash sale checkout completed"
                );
            }
            Ok(CheckoutOutcome::Replayed(order)) => {
                tracing::info!(
                    order_id = %order.id,
                    user_id = user.id,
                    idempotency_key = key.as_str(),
                    outcome = "replayed",
                    latency_ms,
                    "Flash sale checkout replayed"
                );
            }
            Err(error) => {
                let outcome = error
                    .downcast_ref::<FlashSaleError>()
                    .map_or("error", FlashSaleError::code);
                tracing::info!(
                    user_id = user.id,
                    idempotency_key = key.as_str(),
                    outcome,
                    latency_ms,
                    "Flash sale checkout rejected"
                );
            }
        }

        final_result
    }

    async fn run_checkout_tx(
        user: AuthUser,
        key: &IdempotencyKey,
        input: &CheckoutInput,
        request_hash: &str,
        ttl_seconds: i64,
    ) -> laravel::Result<CheckoutOutcome> {
        let user_id = user.id;
        let item_id = input.flash_sale_item_id;
        let quantity = input.quantity;
        let key_str = key.as_str();

        db::transaction(async |tx| {
            let meta = db::query!(
                tx,
                "SELECT flash_price,
                        max_qty_per_user,
                        timezone('UTC', now()) BETWEEN starts_at AND ends_at AS is_active,
                        available_stock >= {quantity} AS in_stock,
                        EXISTS (
                            SELECT 1 FROM flash_sale_orders
                             WHERE user_id = {user_id}
                               AND (idempotency_key = {key_str}
                                    OR (flash_sale_item_id = {item_id} AND status IN ('PENDING', 'PAID')))
                        ) AS has_order
                 FROM flash_sale_items
                 WHERE id = {item_id}"
            )
            .select_one_as::<ItemMeta>()
            .await?;

            if meta.as_ref().is_none_or(|meta| meta.has_order)
                && let Some(existing) = find_order_by_key(user_id, key_str).await?
            {
                return resolve_existing_order(existing, request_hash);
            }

            let Some(meta) = meta else {
                return Err(FlashSaleError::ItemNotFound.into());
            };

            if quantity > meta.max_qty_per_user {
                return Err(InvalidInput::new()
                    .with(
                        "quantity",
                        format!("The quantity field must not be greater than {}.", meta.max_qty_per_user),
                    )
                    .into());
            }

            // This read can only turn a buyer away. Units are granted by the conditional UPDATE below alone,
            // and a buyer with an order goes on to learn whether this is a replay or a second order. An ended
            // sale is left to the UPDATE too, so a repeated click waits for the first one's answer...
            if meta.is_active && !meta.in_stock && !meta.has_order {
                return Err(FlashSaleError::SoldOut.into());
            }

            let order_id = laravel::str::uuid7();
            let unit_price = meta.flash_price;
            let total_amount = unit_price.times(quantity);
            let status = OrderStatus::Pending;

            let inserted = match db::query!(
                tx,
                "INSERT INTO flash_sale_orders (
                     id, flash_sale_item_id, user_id, quantity, unit_price, total_amount,
                     status, idempotency_key, request_hash, expires_at, created_at, updated_at
                 ) VALUES (
                     {order_id}, {item_id}, {user_id}, {quantity}, {unit_price}, {total_amount},
                     {status}, {key_str}, {request_hash},
                     timezone('UTC', now()) + ({ttl_seconds} * interval '1 second'),
                     timezone('UTC', now()),
                     timezone('UTC', now())
                 )
                 ON CONFLICT (user_id, idempotency_key) DO NOTHING
                 RETURNING *"
            )
            .insert_returning_as::<FlashSaleOrder>()
            .await
            {
                Ok(row) => row,
                Err(error) if is_active_user_item_conflict(&error) => {
                    return Err(TxAbort::ActiveOrderConflict.into());
                }
                Err(error) => return Err(error),
            };

            let Some(mut order) = inserted else {
                let existing = find_order_by_key(user_id, key_str)
                    .await?
                    .ok_or_else(|| laravel::Error::msg("idempotent order missing after conflict"))?;

                return resolve_existing_order(existing, request_hash);
            };

            // EXPERIMENT, never merge: read the stock, decide in the application, then write it back...
            let available = db::query!(tx, "SELECT available_stock FROM flash_sale_items WHERE id = {item_id}")
                .scalar::<i32>()
                .await?
                .unwrap_or(0);
            let remaining = available - i32::from(quantity);
            if remaining < 0 {
                return Err(TxAbort::DeductionFailed.into());
            }

            let deducted = db::query!(
                tx,
                "UPDATE flash_sale_items
                    SET available_stock = {remaining},
                        updated_at = timezone('UTC', now())
                  WHERE id = {item_id}
                 RETURNING flash_price, available_stock"
            )
            .update_returning_as::<DeductedStock>()
            .await?;

            let Some(deducted) = deducted else {
                // The sale may have opened since this transaction began, so go by the clock the UPDATE used...
                if !meta.is_active {
                    return Err(FlashSaleError::SaleNotActive.into());
                }

                return Err(TxAbort::DeductionFailed.into());
            };

            if deducted.flash_price != order.unit_price {
                let new_unit = deducted.flash_price;
                let new_total = new_unit.times(quantity);

                db::query!(
                    tx,
                    "UPDATE flash_sale_orders
                        SET unit_price = {new_unit}, total_amount = {new_total}
                      WHERE id = {order_id}"
                )
                .update()
                .await?;

                order.unit_price = new_unit;
                order.total_amount = new_total;
            }

            ExpireOrderWorkflow { order_id: order.id }
                .start()
                .unique(order.id.to_string())
                .await?;

            Ok(CheckoutOutcome::Created(order))
        })
        .await
    }
}

async fn find_order_by_key(user_id: i64, idempotency_key: &str) -> laravel::Result<Option<FlashSaleOrder>> {
    FlashSaleOrder::query()
        .filter(FlashSaleOrder::user_id.eq(user_id) & FlashSaleOrder::idempotency_key.eq(idempotency_key))
        .first()
        .await
}

fn resolve_existing_order(existing: FlashSaleOrder, request_hash: &str) -> laravel::Result<CheckoutOutcome> {
    if existing.request_hash == request_hash {
        Ok(CheckoutOutcome::Replayed(existing))
    } else {
        Err(FlashSaleError::IdempotencyKeyReused.into())
    }
}

async fn classify_deduction_failure(item_id: i64) -> laravel::Error {
    match db::query!(
        "SELECT (timezone('UTC', now()) BETWEEN starts_at AND ends_at) AS is_active
         FROM flash_sale_items
         WHERE id = {item_id}"
    )
    .scalar::<bool>()
    .await
    {
        Ok(None) => FlashSaleError::ItemNotFound.into(),
        Ok(Some(false)) => FlashSaleError::SaleNotActive.into(),
        Ok(Some(true)) => FlashSaleError::SoldOut.into(),
        Err(error) => error,
    }
}

fn is_active_user_item_conflict(error: &laravel::Error) -> bool {
    matches!(
        error.downcast_ref::<sqlx::Error>(),
        Some(sqlx::Error::Database(db_error))
            if db_error.is_unique_violation() && db_error.constraint() == Some(ACTIVE_USER_ITEM_INDEX)
    )
}
