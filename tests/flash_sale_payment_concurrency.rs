use std::sync::Arc;

use app::http::guards::AuthUser;
use app::models::{FlashSaleItem, FlashSaleOrder, OrderStatus};
use app::services::{CheckoutInput, CheckoutService, ExpireOutcome, ExpiryService, PayInput, PaymentService};
use app::support::{FlashSaleError, IdempotencyKey, Rupiah};
use laravel::db;
use laravel::model::create;
use laravel::task;
use laravel::testing::prelude::*;
use laravel::workflow;
use tokio::sync::{Barrier, Mutex, OnceCell};

static MIGRATED: OnceCell<()> = OnceCell::const_new();
// Keep concurrency tests from fighting over PostgreSQL's 100-connection limit in CI...
static TEST_GUARD: Mutex<()> = Mutex::const_new(());

fn app_for_concurrency() -> Application {
    app::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("APP_ENV", "testing"),
            ("APP_DEBUG", "false"),
            ("DB_MAX_CONNECTIONS", "30"),
            ("QUEUE_CONNECTION", "sync"),
            ("WORKFLOW_STORE", "memory"),
        ])
        .create()
}

async fn ensure_migrated(app: &Application) {
    MIGRATED
        .get_or_init(|| async {
            app.command("migrate --force").await.assert_successful();
            purge_interrupted_runs().await.unwrap();
        })
        .await;
}

async fn purge_interrupted_runs() -> laravel::Result<()> {
    let leftovers = FlashSaleItem::query()
        .filter(FlashSaleItem::sku.starts_with("FS-PAY-"))
        .pluck(FlashSaleItem::id)
        .await?;

    cleanup_items(&leftovers).await
}

async fn cleanup_items(item_ids: &[i64]) -> laravel::Result<()> {
    if item_ids.is_empty() {
        return Ok(());
    }

    FlashSaleOrder::query()
        .filter(FlashSaleOrder::flash_sale_item_id.is_in(item_ids.to_vec()))
        .delete()
        .await?;

    FlashSaleItem::query()
        .filter(FlashSaleItem::id.is_in(item_ids.to_vec()))
        .delete()
        .await?;

    Ok(())
}

async fn assert_stock_invariant(item_id: i64) -> laravel::Result<()> {
    let item = FlashSaleItem::find_or_fail(item_id).await?;
    let active_qty = db::query!(
        "SELECT COALESCE(SUM(quantity), 0)::bigint
         FROM flash_sale_orders
         WHERE flash_sale_item_id = {item_id}
           AND status IN ('PENDING', 'PAID')"
    )
    .scalar::<i64>()
    .await?
    .unwrap_or(0);

    assert_eq!(
        i64::from(item.total_stock),
        i64::from(item.available_stock) + active_qty,
        "stock invariant violated for item {item_id}: total={}, available={}, active_qty={active_qty}",
        item.total_stock,
        item.available_stock,
    );

    Ok(())
}

#[laravel::test(app = app_for_concurrency)]
async fn racing_pay_and_expire_100_times_never_produces_both_paid_and_restocked(
    app: Application,
) -> laravel::Result<()> {
    let _guard = TEST_GUARD.lock().await;
    ensure_migrated(&app).await;
    let _workflows = workflow::fake();

    let item = create!(FlashSaleItem::factory() {
        sku: format!("FS-PAY-RACE-{}", laravel::str::uuid7()),
        original_price: Rupiah(1_000_000),
        flash_price: Rupiah(500_000),
        total_stock: 200,
        available_stock: 200,
        max_qty_per_user: 1,
    })
    .await?;

    let mut paid_wins = 0_usize;
    let mut expired_wins = 0_usize;

    for round in 0..100_i64 {
        let user_id = 900_000 + round;
        let key = IdempotencyKey::parse(Some(&format!("pay-race-{round:03}-{}", laravel::str::uuid7())))?;

        let order = match CheckoutService::checkout(
            AuthUser { id: user_id },
            key,
            CheckoutInput {
                flash_sale_item_id: item.id,
                quantity: 1,
            },
        )
        .await?
        {
            app::services::CheckoutOutcome::Created(order) => order,
            app::services::CheckoutOutcome::Replayed(_) => {
                return Err(laravel::Error::msg("unexpected replay in race setup"));
            }
        };

        let order_id = order.id;

        // Place expires_at right around Postgres now() so both pay (> now) and expire (<= now)
        // genuinely race at the boundary across the 100 rounds...
        let offset_ms: i64 = match round % 3 {
            0 => 0,
            1 => 2,
            _ => -1,
        };
        db::query!(
            "UPDATE flash_sale_orders
                SET expires_at = timezone('UTC', now()) + ({offset_ms} * interval '1 millisecond')
              WHERE id = {order_id}"
        )
        .update()
        .await?;

        let stock_before_race = FlashSaleItem::find_or_fail(item.id).await?.available_stock;
        let barrier = Arc::new(Barrier::new(2));

        let b_pay = Arc::clone(&barrier);
        let payment_ref = format!("SIM-RACE-{round:03}-{}", &order_id.to_string()[..12]);
        let pay_handle = task::spawn(async move {
            b_pay.wait().await;
            PaymentService::pay(AuthUser { id: user_id }, order_id, PayInput { payment_ref }).await
        });

        let b_exp = Arc::clone(&barrier);
        let expire_handle = task::spawn(async move {
            b_exp.wait().await;
            ExpiryService::expire(order_id).await
        });

        let pay_result = pay_handle.await?;
        let expire_result = expire_handle.await??;

        let pay_won = pay_result.is_ok();
        let expire_won = matches!(expire_result, ExpireOutcome::Expired { .. });

        assert!(
            !(pay_won && expire_won),
            "round {round}: BOTH pay and expire succeeded!"
        );

        let final_order = FlashSaleOrder::find_or_fail(order_id).await?;
        let stock_after_race = FlashSaleItem::find_or_fail(item.id).await?.available_stock;

        if pay_won {
            paid_wins += 1;
            assert_eq!(final_order.status, OrderStatus::Paid);
            assert!(final_order.paid_at.is_some());
            assert!(final_order.expired_at.is_none());
            assert_eq!(stock_after_race, stock_before_race);

            // Running expire again on a PAID order must never restock...
            assert_eq!(
                ExpiryService::expire(order_id).await?,
                ExpireOutcome::Skipped(OrderStatus::Paid)
            );
            assert_eq!(
                FlashSaleItem::find_or_fail(item.id).await?.available_stock,
                stock_before_race
            );
        } else if expire_won {
            expired_wins += 1;
            assert!(matches!(
                pay_result,
                Err(ref err) if matches!(err.downcast_ref::<FlashSaleError>(), Some(FlashSaleError::OrderExpired))
            ));
            assert_eq!(final_order.status, OrderStatus::Expired);
            assert!(final_order.expired_at.is_some());
            assert!(final_order.paid_at.is_none());
            assert_eq!(stock_after_race, stock_before_race + 1);
        } else {
            // Rare case: pay lost because expires_at passed just after expire saw expires_at > now().
            // Order is still PENDING and stock was not restocked; expire will cleanly claim it next...
            assert_eq!(final_order.status, OrderStatus::Pending);
            assert_eq!(stock_after_race, stock_before_race);
        }

        assert_stock_invariant(item.id).await?;
    }

    assert!(paid_wins > 0, "expected pay to win in some rounds");
    assert!(expired_wins > 0, "expected expire to win in some rounds");

    cleanup_items(&[item.id]).await?;
    Ok(())
}

#[laravel::test(app = app_for_concurrency)]
async fn concurrent_pay_with_same_ref_both_succeed_idempotently(app: Application) -> laravel::Result<()> {
    let _guard = TEST_GUARD.lock().await;
    ensure_migrated(&app).await;
    let _workflows = workflow::fake();

    let item = create!(FlashSaleItem::factory() {
        sku: format!("FS-PAY-SAME-{}", laravel::str::uuid7()),
        total_stock: 20,
        available_stock: 20,
    })
    .await?;

    for round in 0..10_i64 {
        let user_id = 910_000 + round;
        let order = create!(FlashSaleOrder::factory() {
            flash_sale_item_id: item.id,
            user_id: user_id,
            status: OrderStatus::Pending,
            expires_at: laravel::now() + 5.minutes(),
        })
        .await?;

        let shared_ref = format!("SIM-SAME-{round:02}-{}", &order.id.to_string()[..12]);
        let barrier = Arc::new(Barrier::new(2));

        let b1 = Arc::clone(&barrier);
        let r1 = shared_ref.clone();
        let h1 = task::spawn(async move {
            b1.wait().await;
            PaymentService::pay(AuthUser { id: user_id }, order.id, PayInput { payment_ref: r1 }).await
        });

        let b2 = Arc::clone(&barrier);
        let r2 = shared_ref.clone();
        let h2 = task::spawn(async move {
            b2.wait().await;
            PaymentService::pay(AuthUser { id: user_id }, order.id, PayInput { payment_ref: r2 }).await
        });

        let first = h1.await??;
        let second = h2.await??;

        assert_eq!(first.id, order.id);
        assert_eq!(second.id, order.id);
        assert_eq!(first.status, OrderStatus::Paid);
        assert_eq!(second.status, OrderStatus::Paid);
        assert_eq!(first.payment_ref.as_deref(), Some(shared_ref.as_str()));
        assert_eq!(second.payment_ref.as_deref(), Some(shared_ref.as_str()));
        assert_eq!(first.paid_at, second.paid_at);
    }

    cleanup_items(&[item.id]).await?;
    Ok(())
}

#[laravel::test(app = app_for_concurrency)]
async fn concurrent_pay_with_different_refs_yields_one_200_and_one_409(app: Application) -> laravel::Result<()> {
    let _guard = TEST_GUARD.lock().await;
    ensure_migrated(&app).await;
    let _workflows = workflow::fake();

    let item = create!(FlashSaleItem::factory() {
        sku: format!("FS-PAY-DIFF-{}", laravel::str::uuid7()),
        total_stock: 20,
        available_stock: 20,
    })
    .await?;

    for round in 0..10_i64 {
        let user_id = 920_000 + round;
        let order = create!(FlashSaleOrder::factory() {
            flash_sale_item_id: item.id,
            user_id: user_id,
            status: OrderStatus::Pending,
            expires_at: laravel::now() + 5.minutes(),
        })
        .await?;

        let barrier = Arc::new(Barrier::new(2));
        let ref_a = format!("SIM-DIFF-A{round:02}-{}", &order.id.to_string()[..10]);
        let ref_b = format!("SIM-DIFF-B{round:02}-{}", &order.id.to_string()[..10]);

        let b1 = Arc::clone(&barrier);
        let h1 = task::spawn(async move {
            b1.wait().await;
            PaymentService::pay(AuthUser { id: user_id }, order.id, PayInput { payment_ref: ref_a }).await
        });

        let b2 = Arc::clone(&barrier);
        let h2 = task::spawn(async move {
            b2.wait().await;
            PaymentService::pay(AuthUser { id: user_id }, order.id, PayInput { payment_ref: ref_b }).await
        });

        let results = [h1.await?, h2.await?];
        let ok_count = results.iter().filter(|res| res.is_ok()).count();
        let conflict_count = results
            .iter()
            .filter(|res| {
                matches!(
                    res,
                    Err(err) if matches!(err.downcast_ref::<FlashSaleError>(), Some(FlashSaleError::OrderAlreadyPaid))
                )
            })
            .count();

        assert_eq!(ok_count, 1, "round {round}: expected 1 success");
        assert_eq!(conflict_count, 1, "round {round}: expected 1 ORDER_ALREADY_PAID");
    }

    cleanup_items(&[item.id]).await?;
    Ok(())
}
