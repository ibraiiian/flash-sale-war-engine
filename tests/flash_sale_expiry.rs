use app::models::{FlashSaleItem, FlashSaleOrder, OrderStatus};
use app::services::{ExpireOutcome, ExpiryService, SweepSummary};
use laravel::db;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::workflow;

async fn reserved_item(stock: i32, reserved: i32) -> laravel::Result<FlashSaleItem> {
    create!(FlashSaleItem::factory() {
        total_stock: stock,
        available_stock: stock - reserved,
    })
    .await
}

async fn overdue_order(item: &FlashSaleItem, user_id: i64) -> laravel::Result<FlashSaleOrder> {
    create!(FlashSaleOrder::factory() {
        flash_sale_item_id: item.id,
        user_id: user_id,
        expires_at: laravel::now() - 1.minutes(),
    })
    .await
}

async fn available_stock(item: &FlashSaleItem) -> laravel::Result<i32> {
    Ok(FlashSaleItem::find_or_fail(item.id).await?.available_stock)
}

#[laravel::test]
async fn expiring_twice_restocks_only_once(_app: Application) -> laravel::Result<()> {
    let item = create!(FlashSaleItem::factory() {
        total_stock: 10,
        available_stock: 5,
        max_qty_per_user: 2,
    })
    .await?;
    let order = create!(FlashSaleOrder::factory() {
        flash_sale_item_id: item.id,
        quantity: 2,
        total_amount: app::support::Rupiah(1_998_000),
        expires_at: laravel::now() - 1.minutes(),
    })
    .await?;

    assert_eq!(
        ExpiryService::expire(order.id).await?,
        ExpireOutcome::Expired { restocked: 2 }
    );
    assert_eq!(
        ExpiryService::expire(order.id).await?,
        ExpireOutcome::Skipped(OrderStatus::Expired)
    );

    let expired = FlashSaleOrder::find_or_fail(order.id).await?;
    assert_eq!(expired.status, OrderStatus::Expired);
    assert!(expired.expired_at.is_some());
    assert_eq!(available_stock(&item).await?, 7);

    Ok(())
}

#[laravel::test]
async fn paid_undue_and_missing_orders_are_skipped_without_restock(_app: Application) -> laravel::Result<()> {
    let item = reserved_item(10, 2).await?;
    let paid = create!(FlashSaleOrder::factory() {
        flash_sale_item_id: item.id,
        user_id: 1,
        status: OrderStatus::Paid,
        expires_at: laravel::now() - 1.minutes(),
    })
    .await?;
    let undue = create!(FlashSaleOrder::factory() {
        flash_sale_item_id: item.id,
        user_id: 2,
        expires_at: laravel::now() + 5.minutes(),
    })
    .await?;

    assert_eq!(
        ExpiryService::expire(paid.id).await?,
        ExpireOutcome::Skipped(OrderStatus::Paid)
    );
    assert_eq!(
        ExpiryService::expire(undue.id).await?,
        ExpireOutcome::Skipped(OrderStatus::Pending)
    );
    assert_eq!(
        ExpiryService::expire(laravel::str::uuid7()).await?,
        ExpireOutcome::NotFound
    );
    assert_eq!(available_stock(&item).await?, 8);

    Ok(())
}

#[laravel::test]
async fn stock_returns_even_after_the_sale_has_ended(_app: Application) -> laravel::Result<()> {
    let mut item = reserved_item(10, 1).await?;
    update!(item {
        starts_at: laravel::now() - 2.hours(),
        ends_at: laravel::now() - 1.hours(),
    })
    .await?;
    let order = overdue_order(&item, 1).await?;

    ExpiryService::expire(order.id).await?;

    assert_eq!(available_stock(&item).await?, 10);

    Ok(())
}

#[laravel::test]
async fn restock_above_total_stock_is_rejected_and_leaves_the_order_pending(_app: Application) -> laravel::Result<()> {
    let item = reserved_item(10, 0).await?;
    let order = overdue_order(&item, 1).await?;

    let error = ExpiryService::expire(order.id).await.unwrap_err();

    assert!(db::is_check_violation(&error), "unexpected error: {error}");
    assert_eq!(
        FlashSaleOrder::find_or_fail(order.id).await?.status,
        OrderStatus::Pending
    );
    assert_eq!(available_stock(&item).await?, 10);

    Ok(())
}

#[laravel::test]
async fn user_can_checkout_again_after_their_order_expired(app: Application) -> laravel::Result<()> {
    let _workflows = workflow::fake();
    let item = reserved_item(1, 1).await?;
    let order = overdue_order(&item, 77).await?;

    app.command("orders:expire-stale").await.assert_successful();
    app.post("/api/v1/flash-sales/checkout")
        .header("x-user-id", "77")
        .header("idempotency-key", "after-expiry-0001")
        .json(json!({ "flash_sale_item_id": item.id, "quantity": 1 }))
        .await
        .assert_created();

    assert_eq!(
        FlashSaleOrder::find_or_fail(order.id).await?.status,
        OrderStatus::Expired
    );
    assert_eq!(available_stock(&item).await?, 0);

    Ok(())
}

#[laravel::test]
async fn sweep_drains_more_than_one_batch_and_only_touches_overdue_pending_orders(
    _app: Application,
) -> laravel::Result<()> {
    let item = reserved_item(600, 552).await?;
    let item_id = item.id;
    FlashSaleOrder::factory()
        .state(move |order, fake| {
            order
                .flash_sale_item_id(item_id)
                .user_id(fake.unique().number(1..=1_000_000))
                .expires_at(laravel::now() - 1.minutes())
        })
        .count(550)
        .create()
        .await?;
    create!(FlashSaleOrder::factory() {
        flash_sale_item_id: item.id,
        user_id: 2_000_001,
        status: OrderStatus::Paid,
        expires_at: laravel::now() - 1.minutes(),
    })
    .await?;
    create!(FlashSaleOrder::factory() {
        flash_sale_item_id: item.id,
        user_id: 2_000_002,
        expires_at: laravel::now() + 5.minutes(),
    })
    .await?;

    let summary = ExpiryService::expire_stale().await?;

    assert_eq!(
        summary,
        SweepSummary {
            expired: 550,
            ..SweepSummary::default()
        }
    );
    assert_eq!(available_stock(&item).await?, 598);
    assert_eq!(ExpiryService::expire_stale().await?, SweepSummary::default());

    Ok(())
}

#[laravel::test]
async fn one_order_that_cannot_be_restocked_does_not_stop_the_sweep(app: Application) -> laravel::Result<()> {
    let corrupted = reserved_item(10, 0).await?;
    let healthy = reserved_item(10, 1).await?;
    let stuck = overdue_order(&corrupted, 1).await?;
    let expirable = overdue_order(&healthy, 2).await?;

    app.command("orders:expire-stale").await.assert_failed();

    assert_eq!(
        FlashSaleOrder::find_or_fail(stuck.id).await?.status,
        OrderStatus::Pending
    );
    assert_eq!(
        FlashSaleOrder::find_or_fail(expirable.id).await?.status,
        OrderStatus::Expired
    );
    assert_eq!(available_stock(&healthy).await?, 10);

    Ok(())
}
