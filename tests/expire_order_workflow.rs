use app::models::{FlashSaleItem, FlashSaleOrder, OrderStatus};
use app::services::ExpiryService;
use app::workflows::ExpireOrderWorkflow;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::workflow::{self, Started};

async fn pending_order(available_stock: i32) -> laravel::Result<(FlashSaleItem, FlashSaleOrder)> {
    let item = create!(FlashSaleItem::factory() {
        total_stock: 10,
        available_stock: available_stock,
    })
    .await?;
    let order = create!(FlashSaleOrder::factory() {
        flash_sale_item_id: item.id,
        expires_at: laravel::now() - 1.seconds(),
    })
    .await?;

    Ok((item, order))
}

#[laravel::test]
async fn unpaid_order_expires_and_restocks_after_the_payment_ttl(app: Application) -> laravel::Result<()> {
    let (item, order) = pending_order(9).await?;

    let run = app.workflow(ExpireOrderWorkflow { order_id: order.id }).await;
    run.assert_sleeping();
    assert_eq!(
        FlashSaleOrder::find_or_fail(order.id).await?.status,
        OrderStatus::Pending
    );

    app.travel(5.minutes());
    run.advance().await.assert_step_ran("expire").assert_completed();

    let expired = FlashSaleOrder::find_or_fail(order.id).await?;
    assert_eq!(expired.status, OrderStatus::Expired);
    assert!(expired.expired_at.is_some());
    assert_eq!(FlashSaleItem::find_or_fail(item.id).await?.available_stock, 10);

    Ok(())
}

#[laravel::test]
async fn order_paid_before_the_ttl_is_left_untouched(app: Application) -> laravel::Result<()> {
    let (item, mut order) = pending_order(9).await?;

    let run = app.workflow(ExpireOrderWorkflow { order_id: order.id }).await;
    update!(order {
        status: OrderStatus::Paid,
        paid_at: Some(laravel::now().timestamp()),
    })
    .await?;

    app.travel(5.minutes());
    run.advance().await.assert_completed();

    let paid = FlashSaleOrder::find_or_fail(order.id).await?;
    assert_eq!(paid.status, OrderStatus::Paid);
    assert!(paid.expired_at.is_none());
    assert_eq!(paid.updated_at, order.updated_at);
    assert_eq!(FlashSaleItem::find_or_fail(item.id).await?.available_stock, 9);

    Ok(())
}

#[laravel::test]
async fn deleted_order_completes_the_run(app: Application) -> laravel::Result<()> {
    let (_, order) = pending_order(9).await?;
    let run = app.workflow(ExpireOrderWorkflow { order_id: order.id }).await;
    order.delete().await?;

    app.travel(5.minutes());
    run.advance().await.assert_completed();

    Ok(())
}

#[laravel::test]
async fn waking_before_the_database_deadline_waits_for_the_remaining_time(app: Application) -> laravel::Result<()> {
    let (item, mut order) = pending_order(9).await?;
    update!(order {
        expires_at: laravel::now() + 2.minutes()
    })
    .await?;
    let run = app.workflow(ExpireOrderWorkflow { order_id: order.id }).await;

    // Only the application clock travels, so the database still sees two minutes left...
    app.travel(5.minutes());
    run.advance().await.assert_retrying("expire");
    app.travel(1.minutes());
    run.advance().await.assert_step_tries("expire", 1);
    assert_eq!(FlashSaleItem::find_or_fail(item.id).await?.available_stock, 9);

    app.travel_back();
    update!(order {
        expires_at: laravel::now() - 1.seconds()
    })
    .await?;
    app.travel(8.minutes());
    run.advance().await.assert_completed();
    assert_eq!(FlashSaleItem::find_or_fail(item.id).await?.available_stock, 10);

    Ok(())
}

#[laravel::test]
async fn step_that_always_fails_stops_after_five_tries(app: Application) -> laravel::Result<()> {
    // Full stock with an order still reserved makes every restock break the CHECK constraint...
    let (item, order) = pending_order(10).await?;
    let run = app.workflow(ExpireOrderWorkflow { order_id: order.id }).await;

    app.travel(5.minutes());
    run.advance().await;
    for attempt in 1..5 {
        run.assert_step_tries("expire", attempt).assert_retrying("expire");
        app.travel(1.minutes());
        run.advance().await;
    }

    run.assert_step_tries("expire", 5).assert_failed();
    assert_eq!(
        FlashSaleOrder::find_or_fail(order.id).await?.status,
        OrderStatus::Pending
    );
    assert_eq!(FlashSaleItem::find_or_fail(item.id).await?.available_stock, 10);

    Ok(())
}

#[laravel::test]
async fn starting_twice_for_one_order_keeps_a_single_run(_app: Application) -> laravel::Result<()> {
    let (_, order) = pending_order(9).await?;
    let start = || {
        ExpireOrderWorkflow { order_id: order.id }
            .start()
            .unique(order.id.to_string())
    };

    let first = start().await?;
    let second = start().await?;

    assert!(matches!(first, Started::New(_)));
    assert!(matches!(second, Started::Existing(id) if id == first.id()));

    Ok(())
}

#[laravel::test]
async fn sweeper_expires_the_order_of_a_cancelled_run(_app: Application) -> laravel::Result<()> {
    let (item, order) = pending_order(9).await?;
    let run_id = ExpireOrderWorkflow { order_id: order.id }.start().await?;
    workflow::cancel(run_id).await?;

    assert_eq!(ExpiryService::expire_stale().await?.expired, 1);
    assert_eq!(FlashSaleItem::find_or_fail(item.id).await?.available_stock, 10);

    Ok(())
}
