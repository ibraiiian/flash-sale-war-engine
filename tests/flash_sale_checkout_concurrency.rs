use std::sync::Arc;

use app::http::guards::AuthUser;
use app::models::{FlashSaleItem, FlashSaleOrder};
use app::services::{CheckoutInput, CheckoutOutcome, CheckoutService};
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
        .filter(FlashSaleItem::sku.starts_with("FS-CONC-"))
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
async fn concurrent_200_users_on_10_stock_never_oversells_across_20_rounds(app: Application) -> laravel::Result<()> {
    let _guard = TEST_GUARD.lock().await;
    ensure_migrated(&app).await;
    let _workflows = workflow::fake();

    let mut created_items = Vec::with_capacity(20);

    for round in 0..20_u64 {
        let item = create!(FlashSaleItem::factory() {
            sku: format!("FS-CONC-{}", laravel::str::uuid7()),
            original_price: Rupiah(2_000_000),
            flash_price: Rupiah(999_000),
            total_stock: 10,
            available_stock: 10,
            max_qty_per_user: 1,
        })
        .await?;
        created_items.push(item.id);

        let barrier = Arc::new(Barrier::new(200));
        let mut handles = Vec::with_capacity(200);
        let base_user_id = 100_000_i64 + i64::try_from(round).unwrap_or(0) * 1_000;

        for idx in 0..200_i64 {
            let barrier = Arc::clone(&barrier);
            let item_id = item.id;
            let user_id = base_user_id + idx;
            let key = IdempotencyKey::parse(Some(&format!("war-r{round:02}-u{idx:03}-{}", laravel::str::uuid7())))?;

            handles.push(task::spawn(async move {
                barrier.wait().await;
                CheckoutService::checkout(
                    AuthUser { id: user_id },
                    key,
                    CheckoutInput {
                        flash_sale_item_id: item_id,
                        quantity: 1,
                    },
                )
                .await
            }));
        }

        let mut created = 0_usize;
        let mut sold_out = 0_usize;

        for handle in handles {
            let outcome = handle.await?;
            match outcome {
                Ok(CheckoutOutcome::Created(_)) => created += 1,
                Ok(CheckoutOutcome::Replayed(_)) => {
                    return Err(laravel::Error::msg(format!("unexpected replay in round {round}")));
                }
                Err(error) if matches!(error.downcast_ref::<FlashSaleError>(), Some(FlashSaleError::SoldOut)) => {
                    sold_out += 1;
                }
                Err(error) => {
                    return Err(laravel::Error::msg(format!(
                        "unexpected error in round {round}: {error}"
                    )));
                }
            }
        }

        assert_eq!(created, 10, "round {round}: expected 10 created");
        assert_eq!(sold_out, 190, "round {round}: expected 190 sold_out");

        let refreshed = FlashSaleItem::find_or_fail(item.id).await?;
        assert_eq!(refreshed.available_stock, 0, "round {round}: stock must be 0");
        assert_stock_invariant(item.id).await?;
    }

    cleanup_items(&created_items).await?;
    Ok(())
}

#[laravel::test(app = app_for_concurrency)]
async fn concurrent_50_requests_with_same_idempotency_key_create_exactly_one_order(
    app: Application,
) -> laravel::Result<()> {
    let _guard = TEST_GUARD.lock().await;
    ensure_migrated(&app).await;
    let _workflows = workflow::fake();

    let item = create!(FlashSaleItem::factory() {
        sku: format!("FS-IDEMP-{}", laravel::str::uuid7()),
        total_stock: 50,
        available_stock: 50,
        max_qty_per_user: 1,
    })
    .await?;

    let shared_key = format!("idem-burst-{}", laravel::str::uuid7());
    let barrier = Arc::new(Barrier::new(50));
    let mut handles = Vec::with_capacity(50);

    for _ in 0..50 {
        let barrier = Arc::clone(&barrier);
        let key = IdempotencyKey::parse(Some(&shared_key))?;
        let item_id = item.id;

        handles.push(task::spawn(async move {
            barrier.wait().await;
            CheckoutService::checkout(
                AuthUser { id: 700_001 },
                key,
                CheckoutInput {
                    flash_sale_item_id: item_id,
                    quantity: 1,
                },
            )
            .await
        }));
    }

    let mut created_count = 0_usize;
    let mut replayed_count = 0_usize;
    let mut order_ids = Vec::with_capacity(50);

    for handle in handles {
        match handle.await?? {
            CheckoutOutcome::Created(order) => {
                created_count += 1;
                order_ids.push(order.id);
            }
            CheckoutOutcome::Replayed(order) => {
                replayed_count += 1;
                order_ids.push(order.id);
            }
        }
    }

    assert_eq!(created_count, 1);
    assert_eq!(replayed_count, 49);
    assert!(order_ids.windows(2).all(|pair| pair[0] == pair[1]));

    let orders_in_db = FlashSaleOrder::query()
        .filter(FlashSaleOrder::flash_sale_item_id.eq(item.id))
        .count()
        .await?;
    assert_eq!(orders_in_db, 1);

    let refreshed = FlashSaleItem::find_or_fail(item.id).await?;
    assert_eq!(refreshed.available_stock, 49);
    assert_stock_invariant(item.id).await?;

    cleanup_items(&[item.id]).await?;
    Ok(())
}

#[laravel::test(app = app_for_concurrency)]
async fn concurrent_requests_with_same_key_and_different_body_yield_one_winner_and_one_422(
    app: Application,
) -> laravel::Result<()> {
    let _guard = TEST_GUARD.lock().await;
    ensure_migrated(&app).await;
    let _workflows = workflow::fake();

    let item_a = create!(FlashSaleItem::factory() {
        sku: format!("FS-RACE-A-{}", laravel::str::uuid7()),
        total_stock: 20,
        available_stock: 20,
    })
    .await?;
    let item_b = create!(FlashSaleItem::factory() {
        sku: format!("FS-RACE-B-{}", laravel::str::uuid7()),
        total_stock: 20,
        available_stock: 20,
    })
    .await?;

    for attempt in 0..10_i64 {
        let key_str = format!("race-diff-{attempt}-{}", laravel::str::uuid7());
        let user_id = 800_000 + attempt;
        let barrier = Arc::new(Barrier::new(2));

        let b1 = Arc::clone(&barrier);
        let k1 = IdempotencyKey::parse(Some(&key_str))?;
        let t1 = task::spawn(async move {
            b1.wait().await;
            CheckoutService::checkout(
                AuthUser { id: user_id },
                k1,
                CheckoutInput {
                    flash_sale_item_id: item_a.id,
                    quantity: 1,
                },
            )
            .await
        });

        let b2 = Arc::clone(&barrier);
        let k2 = IdempotencyKey::parse(Some(&key_str))?;
        let t2 = task::spawn(async move {
            b2.wait().await;
            CheckoutService::checkout(
                AuthUser { id: user_id },
                k2,
                CheckoutInput {
                    flash_sale_item_id: item_b.id,
                    quantity: 1,
                },
            )
            .await
        });

        let results = [t1.await?, t2.await?];
        let winners = results
            .iter()
            .filter(|res| matches!(res, Ok(CheckoutOutcome::Created(_))))
            .count();
        let reused = results
            .iter()
            .filter(|res| {
                matches!(
                    res,
                    Err(error) if matches!(
                        error.downcast_ref::<FlashSaleError>(),
                        Some(FlashSaleError::IdempotencyKeyReused)
                    )
                )
            })
            .count();

        assert_eq!(winners, 1, "attempt {attempt}: expected 1 winner");
        assert_eq!(reused, 1, "attempt {attempt}: expected 1 IDEMPOTENCY_KEY_REUSED");
    }

    assert_stock_invariant(item_a.id).await?;
    assert_stock_invariant(item_b.id).await?;

    cleanup_items(&[item_a.id, item_b.id]).await?;
    Ok(())
}

#[laravel::test(app = app_for_concurrency)]
async fn repeated_click_after_the_sale_ends_waits_for_the_first_clicks_order(app: Application) -> laravel::Result<()> {
    let _guard = TEST_GUARD.lock().await;
    ensure_migrated(&app).await;
    let _workflows = workflow::fake();
    let item = create!(FlashSaleItem::factory() {
        sku: format!("FS-CONC-END-{}", laravel::str::uuid7()),
        ends_at: laravel::now() + 2.seconds(),
    })
    .await?;
    let item_id = item.id;
    let key = format!("sale-end-{}", laravel::str::uuid7());
    let click = || {
        let key = IdempotencyKey::parse(Some(&key));
        task::spawn(async move {
            CheckoutService::checkout(
                AuthUser { id: 930_000 },
                key?,
                CheckoutInput {
                    flash_sale_item_id: item_id,
                    quantity: 1,
                },
            )
            .await
        })
    };

    // The first click reaches the item row in time and queues there until after the sale has ended...
    let mut blocker = db::begin().await?;
    db::query!(
        blocker,
        "SELECT id FROM flash_sale_items WHERE id = {item_id} FOR UPDATE"
    )
    .scalar::<i64>()
    .await?;
    let first = click();
    tokio::time::sleep(std::time::Duration::from_millis(2_200)).await;
    let second = click();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    blocker.rollback().await?;

    let (CheckoutOutcome::Created(first), CheckoutOutcome::Replayed(second)) = (first.await??, second.await??) else {
        return Err(laravel::Error::msg("expected one created order and one replay"));
    };
    assert_eq!(first.id, second.id);

    cleanup_items(&[item_id]).await
}

#[laravel::test(app = app_for_concurrency)]
async fn click_just_before_the_sale_opens_is_told_it_is_not_active_rather_than_sold_out(
    app: Application,
) -> laravel::Result<()> {
    let _guard = TEST_GUARD.lock().await;
    ensure_migrated(&app).await;
    let _workflows = workflow::fake();
    let item = create!(FlashSaleItem::factory() {
        sku: format!("FS-CONC-OPEN-{}", laravel::str::uuid7()),
        starts_at: laravel::now() + 2.seconds(),
    })
    .await?;
    let item_id = item.id;

    // Holding the item row keeps an early click inside its transaction until the sale has opened...
    let mut blocker = db::begin().await?;
    db::query!(
        blocker,
        "SELECT id FROM flash_sale_items WHERE id = {item_id} FOR UPDATE"
    )
    .scalar::<i64>()
    .await?;
    let early = task::spawn(async move {
        CheckoutService::checkout(
            AuthUser { id: 940_000 },
            IdempotencyKey::parse(Some(&format!("sale-open-{}", laravel::str::uuid7())))?,
            CheckoutInput {
                flash_sale_item_id: item_id,
                quantity: 1,
            },
        )
        .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(2_200)).await;
    blocker.rollback().await?;

    let error = early.await?.unwrap_err();
    assert!(
        matches!(error.downcast_ref(), Some(FlashSaleError::SaleNotActive)),
        "unexpected error: {error}"
    );

    cleanup_items(&[item_id]).await
}
