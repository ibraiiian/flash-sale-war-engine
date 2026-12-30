use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use app::http::guards::AuthUser;
use app::models::{FlashSaleItem, FlashSaleOrder, OrderStatus};
use app::services::{CheckoutInput, CheckoutOutcome, CheckoutService, ExpiryService};
use app::support::{IdempotencyKey, Rupiah};
use app::workflows::ExpireOrderWorkflow;
use laravel::db;
use laravel::model::create;
use laravel::str::Uuid;
use laravel::task;
use laravel::testing::prelude::*;
use tokio::sync::{Mutex, OnceCell};

static MIGRATED: OnceCell<()> = OnceCell::const_new();
// Keep worker tests from fighting over PostgreSQL's 100-connection limit in CI...
static TEST_GUARD: Mutex<()> = Mutex::const_new(());

const APP_KEY: &str = "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
const PAYMENT_TTL_SECONDS: &str = "5";

/// Real workers share committed rows with the test, so each run gets a queue of its own.
fn queue_name() -> String {
    format!("test-expiry-{}", std::process::id())
}

fn envs() -> Vec<(&'static str, String)> {
    vec![
        ("APP_ENV", "testing".to_owned()),
        ("APP_DEBUG", "false".to_owned()),
        ("APP_KEY", APP_KEY.to_owned()),
        ("CACHE_STORE", "memory".to_owned()),
        ("DB_MAX_CONNECTIONS", "20".to_owned()),
        ("DB_QUEUE", queue_name()),
        ("PAYMENT_TTL_SECONDS", PAYMENT_TTL_SECONDS.to_owned()),
        ("QUEUE_CONNECTION", "database".to_owned()),
        ("WORKFLOW_STORE", "database".to_owned()),
    ]
}

fn app_with_real_queue() -> Application {
    app::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs(envs())
        .create()
}

#[derive(Debug, db::FromRow)]
struct OrderLock {
    #[allow(dead_code)]
    id: Uuid,
}

struct Worker(Child);

impl Worker {
    fn start() -> laravel::Result<Self> {
        let child = Command::new(env!("CARGO_BIN_EXE_flash-sale-war-engine"))
            .args(["queue:work", "--concurrency=4", "--sleep=1"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .envs(envs())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;

        Ok(Self(child))
    }

    /// `SIGKILL`, so the worker gets no chance to finish or release its jobs.
    fn kill(mut self) -> laravel::Result<()> {
        self.0.kill()?;
        self.0.wait()?;

        Ok(())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn ensure_migrated(app: &Application) {
    MIGRATED
        .get_or_init(|| async {
            app.command("migrate --force").await.assert_successful();
            purge_interrupted_runs().await.unwrap();
        })
        .await;
}

/// A failed or interrupted run leaves its committed rows behind, and its overdue orders would join this one's sweeps.
async fn purge_interrupted_runs() -> laravel::Result<()> {
    db::query!(
        "DELETE FROM flash_sale_orders
         WHERE flash_sale_item_id IN (SELECT id FROM flash_sale_items WHERE sku LIKE 'FS-WORKER-%')"
    )
    .delete()
    .await?;
    db::query!("DELETE FROM flash_sale_items WHERE sku LIKE 'FS-WORKER-%'")
        .delete()
        .await?;
    db::query!("DELETE FROM jobs WHERE queue LIKE 'test-expiry-%'")
        .delete()
        .await?;
    db::query!(
        "DELETE FROM workflow_steps
         WHERE run_id IN (SELECT id FROM workflow_runs WHERE queue LIKE 'test-expiry-%')"
    )
    .delete()
    .await?;
    db::query!("DELETE FROM workflow_runs WHERE queue LIKE 'test-expiry-%'")
        .delete()
        .await?;

    Ok(())
}

async fn eventually(what: &str, condition: impl AsyncFn() -> laravel::Result<bool>) -> laravel::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(40);

    while !condition().await? {
        if Instant::now() > deadline {
            return Err(laravel::Error::msg(format!("timed out waiting until {what}")));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    Ok(())
}

async fn unfinished_runs() -> laravel::Result<i64> {
    let queue = queue_name();
    let runs = db::query!("SELECT COUNT(*) FROM workflow_runs WHERE queue = {queue} AND finished_at IS NULL")
        .scalar::<i64>()
        .await?;

    Ok(runs.unwrap_or(0))
}

async fn sleeping_runs() -> laravel::Result<i64> {
    let queue = queue_name();
    let runs = db::query!(
        "SELECT COUNT(*) FROM workflow_runs
         WHERE queue = {queue} AND finished_at IS NULL AND leased_until IS NULL AND wake_at > created_at"
    )
    .scalar::<i64>()
    .await?;

    Ok(runs.unwrap_or(0))
}

async fn checkout(item: &FlashSaleItem, user_id: i64) -> laravel::Result<FlashSaleOrder> {
    let outcome = CheckoutService::checkout(
        AuthUser { id: user_id },
        IdempotencyKey::parse(Some(&format!("worker-{}", laravel::str::uuid7())))?,
        CheckoutInput {
            flash_sale_item_id: item.id,
            quantity: 1,
        },
    )
    .await?;

    match outcome {
        CheckoutOutcome::Created(order) => Ok(order),
        CheckoutOutcome::Replayed(_) => Err(laravel::Error::msg("unexpected replay")),
    }
}

async fn item_with_stock(stock: i32) -> laravel::Result<FlashSaleItem> {
    create!(FlashSaleItem::factory() {
        sku: format!("FS-WORKER-{}", laravel::str::uuid7()),
        total_stock: stock,
        available_stock: stock,
    })
    .await
}

async fn available_stock(item: &FlashSaleItem) -> laravel::Result<i32> {
    Ok(FlashSaleItem::find_or_fail(item.id).await?.available_stock)
}

async fn orders_with_status(item_id: i64, status: OrderStatus) -> laravel::Result<u64> {
    FlashSaleOrder::query()
        .filter(FlashSaleOrder::flash_sale_item_id.eq(item_id) & FlashSaleOrder::status.eq(status))
        .count()
        .await
}

async fn cleanup(item: &FlashSaleItem) -> laravel::Result<()> {
    let (item_id, queue) = (item.id, queue_name());

    db::query!("DELETE FROM flash_sale_orders WHERE flash_sale_item_id = {item_id}")
        .delete()
        .await?;
    db::query!("DELETE FROM flash_sale_items WHERE id = {item_id}")
        .delete()
        .await?;
    db::query!("DELETE FROM jobs WHERE queue = {queue}").delete().await?;
    db::query!("DELETE FROM workflow_steps WHERE run_id IN (SELECT id FROM workflow_runs WHERE queue = {queue})")
        .delete()
        .await?;
    db::query!("DELETE FROM workflow_runs WHERE queue = {queue}")
        .delete()
        .await?;

    Ok(())
}

#[laravel::test(app = app_with_real_queue)]
async fn order_expires_after_the_ttl_even_when_the_worker_is_killed_mid_sleep(app: Application) -> laravel::Result<()> {
    let _guard = TEST_GUARD.lock().await;
    ensure_migrated(&app).await;
    let item = item_with_stock(1).await?;
    let order = checkout(&item, 1).await?;
    assert_eq!(available_stock(&item).await?, 0);

    let worker = Worker::start()?;
    eventually("the run sleeps", async || Ok(sleeping_runs().await? == 1)).await?;
    worker.kill()?;
    assert_eq!(
        FlashSaleOrder::find_or_fail(order.id).await?.status,
        OrderStatus::Pending
    );

    let _worker = Worker::start()?;
    eventually("the run completes", async || Ok(unfinished_runs().await? == 0)).await?;

    let order_id = order.id;
    let expired = FlashSaleOrder::find_or_fail(order_id).await?;
    assert_eq!(expired.status, OrderStatus::Expired);
    let overdue = db::query!(
        "SELECT EXTRACT(EPOCH FROM expired_at - expires_at)::float8 FROM flash_sale_orders WHERE id = {order_id}"
    )
    .scalar::<f64>()
    .await?;
    assert!(
        overdue.is_some_and(|seconds| (0.0..10.0).contains(&seconds)),
        "expired {overdue:?}s after its deadline"
    );
    assert_eq!(available_stock(&item).await?, 1);

    cleanup(&item).await
}

#[laravel::test(app = app_with_real_queue)]
async fn worker_killed_mid_step_neither_loses_nor_repeats_the_restock(app: Application) -> laravel::Result<()> {
    let _guard = TEST_GUARD.lock().await;
    ensure_migrated(&app).await;
    let item = item_with_stock(10).await?;
    let order = checkout(&item, 1).await?;
    let (item_id, queue) = (item.id, queue_name());

    let mut blocker = db::begin().await?;
    db::query!(
        blocker,
        "SELECT id FROM flash_sale_items WHERE id = {item_id} FOR UPDATE"
    )
    .scalar::<i64>()
    .await?;

    // Holding the item row freezes the step between claiming the order and restocking it...
    let worker = Worker::start()?;
    eventually("the step blocks on the item row", async || {
        let blocked = db::query!(
            "SELECT COUNT(*) FROM pg_stat_activity
             WHERE datname = current_database()
               AND wait_event_type = 'Lock'
               AND query LIKE '%available_stock = available_stock +%'"
        )
        .scalar::<i64>()
        .await?;

        Ok(blocked == Some(1))
    })
    .await?;
    worker.kill()?;
    blocker.rollback().await?;

    let order_id = order.id;
    eventually("PostgreSQL drops the dead worker's transaction", async || {
        let free = db::query!("SELECT id FROM flash_sale_orders WHERE id = {order_id} FOR UPDATE SKIP LOCKED")
            .select_one_as::<OrderLock>()
            .await?;

        Ok(free.is_some())
    })
    .await?;
    assert_eq!(
        FlashSaleOrder::find_or_fail(order.id).await?.status,
        OrderStatus::Pending
    );
    assert_eq!(available_stock(&item).await?, 9);

    // A dead worker's leases lapse after a minute, so age them instead of waiting...
    db::query!("UPDATE jobs SET reserved_at = reserved_at - interval '2 minutes' WHERE queue = {queue}")
        .update()
        .await?;
    db::query!("UPDATE workflow_runs SET leased_until = leased_until - interval '2 minutes' WHERE queue = {queue}")
        .update()
        .await?;

    let _worker = Worker::start()?;
    eventually("the run completes", async || Ok(unfinished_runs().await? == 0)).await?;

    assert_eq!(
        FlashSaleOrder::find_or_fail(order.id).await?.status,
        OrderStatus::Expired
    );
    assert_eq!(available_stock(&item).await?, 10);
    ExpiryService::expire_stale().await?;
    assert_eq!(available_stock(&item).await?, 10);

    cleanup(&item).await
}

#[laravel::test(app = app_with_real_queue)]
async fn workflow_sweeper_and_two_workers_restock_500_orders_exactly_once(app: Application) -> laravel::Result<()> {
    let _guard = TEST_GUARD.lock().await;
    ensure_migrated(&app).await;
    let item = item_with_stock(1_000).await?;
    // 500 units already sold keep a double restock below the CHECK limit, where it would show up...
    let item_id = item.id;
    create!(FlashSaleOrder::factory() {
        flash_sale_item_id: item.id,
        user_id: 1_000_000,
        quantity: 500,
        total_amount: Rupiah(999_000 * 500),
        status: OrderStatus::Paid,
    })
    .await?;
    db::query!("UPDATE flash_sale_items SET available_stock = 500 WHERE id = {item_id}")
        .update()
        .await?;

    // Overdue orders that were already in the database would count as swept...
    ExpiryService::expire_stale().await?;

    let _workers = [Worker::start()?, Worker::start()?];
    let mut checkouts = Vec::with_capacity(500);
    for user_id in 1..=500 {
        let item = item.clone();
        checkouts.push(task::spawn(async move { checkout(&item, user_id).await }));
    }
    for checkout in checkouts {
        checkout.await??;
    }
    assert_eq!(available_stock(&item).await?, 0);

    // The runs start sleeping after their checkouts, so sweeping at once would leave the workers nothing to race...
    eventually("the workers start expiring orders", async || {
        Ok(orders_with_status(item_id, OrderStatus::Expired).await? > 20)
    })
    .await?;
    let swept = AtomicUsize::new(0);
    eventually("every order left PENDING and every run finished", async || {
        swept.fetch_add(ExpiryService::expire_stale().await?.expired, Ordering::Relaxed);

        Ok(orders_with_status(item_id, OrderStatus::Pending).await? == 0 && unfinished_runs().await? == 0)
    })
    .await?;

    let swept = swept.into_inner();
    assert!(
        (1..500).contains(&swept),
        "the sweeper expired {swept} of 500, so nothing raced"
    );
    let expired = orders_with_status(item_id, OrderStatus::Expired).await?;
    assert_eq!(expired, 500);
    assert_eq!(available_stock(&item).await?, 500);

    cleanup(&item).await
}

#[laravel::test(app = app_with_real_queue)]
async fn step_out_of_tries_fails_the_run_and_leaves_nothing_queued(app: Application) -> laravel::Result<()> {
    let _guard = TEST_GUARD.lock().await;
    ensure_migrated(&app).await;
    // Full stock with an order still reserved makes every restock break the CHECK constraint...
    let item = item_with_stock(5).await?;
    let order = create!(FlashSaleOrder::factory() {
        flash_sale_item_id: item.id,
        expires_at: laravel::now() - 1.minutes(),
    })
    .await?;
    ExpireOrderWorkflow { order_id: order.id }.start().await?;

    for _ in 0..10 {
        app.command("queue:work --stop-when-empty").await.assert_successful();
        app.travel(2.minutes());
    }

    let queue = queue_name();
    let failed = db::query!("SELECT COUNT(*) FROM workflow_runs WHERE queue = {queue} AND status = 'failed'")
        .scalar::<i64>()
        .await?;
    let queued = db::query!("SELECT COUNT(*) FROM jobs WHERE queue = {queue}")
        .scalar::<i64>()
        .await?;
    let tries = db::query!(
        "SELECT MAX(tries)::bigint FROM workflow_steps
         WHERE name = 'expire' AND run_id IN (SELECT id FROM workflow_runs WHERE queue = {queue})"
    )
    .scalar::<i64>()
    .await?;
    assert_eq!((failed, queued, tries), (Some(1), Some(0), Some(5)));

    cleanup(&item).await
}
