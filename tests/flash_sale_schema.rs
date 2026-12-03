use app::models::{FlashSaleItem, FlashSaleOrder, OrderStatus};
use app::support::Rupiah;
use laravel::db;
use laravel::model::create;
use laravel::testing::prelude::*;

#[laravel::test]
async fn negative_stock_is_rejected_by_the_database(_app: Application) {
    let result = create!(FlashSaleItem::factory() { available_stock: -1 }).await;

    let error = result.expect_err("negative stock must be rejected");
    assert!(db::is_check_violation(&error), "{error}");
}

#[laravel::test]
async fn available_stock_cannot_exceed_total_stock(_app: Application) {
    let result = create!(FlashSaleItem::factory() {
        total_stock: 10,
        available_stock: 11,
    })
    .await;

    let error = result.expect_err("available > total must be rejected");
    assert!(db::is_check_violation(&error), "{error}");
}

#[laravel::test]
async fn flash_price_cannot_exceed_original_price(_app: Application) {
    let result = create!(FlashSaleItem::factory() {
        original_price: Rupiah(100),
        flash_price: Rupiah(101),
    })
    .await;

    let error = result.expect_err("flash price above original must be rejected");
    assert!(db::is_check_violation(&error), "{error}");
}

#[laravel::test]
async fn sale_window_must_end_after_it_starts(_app: Application) {
    let now = laravel::now();

    let result = create!(FlashSaleItem::factory() {
        starts_at: now.clone(),
        ends_at: now,
    })
    .await;

    let error = result.expect_err("empty sale window must be rejected");
    assert!(db::is_check_violation(&error), "{error}");
}

#[laravel::test]
async fn total_amount_must_match_unit_price_times_quantity(_app: Application) -> laravel::Result<()> {
    let item = FlashSaleItem::factory().create().await?;

    let result = create!(FlashSaleOrder::factory() {
        flash_sale_item_id: item.id,
        quantity: 2,
        unit_price: Rupiah(1_000),
        total_amount: Rupiah(1_000),
    })
    .await;

    let error = result.expect_err("mismatched total must be rejected");
    assert!(db::is_check_violation(&error), "{error}");

    Ok(())
}

#[laravel::test]
async fn an_idempotency_key_is_unique_per_user(_app: Application) -> laravel::Result<()> {
    let first = FlashSaleItem::factory().create().await?;
    let second = FlashSaleItem::factory().create().await?;

    create!(FlashSaleOrder::factory() {
        flash_sale_item_id: first.id,
        user_id: 7,
        idempotency_key: "same-key-123",
    })
    .await?;

    let result = create!(FlashSaleOrder::factory() {
        flash_sale_item_id: second.id,
        user_id: 7,
        idempotency_key: "same-key-123",
    })
    .await;

    let error = result.expect_err("duplicate idempotency key must be rejected");
    assert!(db::is_unique_violation(&error), "{error}");

    Ok(())
}

#[laravel::test]
async fn the_same_idempotency_key_is_allowed_for_different_users(_app: Application) -> laravel::Result<()> {
    let item = FlashSaleItem::factory().create().await?;

    for user_id in [1, 2] {
        create!(FlashSaleOrder::factory() {
            flash_sale_item_id: item.id,
            user_id: user_id,
            idempotency_key: "shared-key-123",
        })
        .await?;
    }

    Ok(())
}

#[laravel::test]
async fn a_user_has_at_most_one_active_order_per_item(_app: Application) -> laravel::Result<()> {
    let item = FlashSaleItem::factory().create().await?;

    create!(FlashSaleOrder::factory() {
        flash_sale_item_id: item.id,
        user_id: 42,
    })
    .await?;

    let result = create!(FlashSaleOrder::factory() {
        flash_sale_item_id: item.id,
        user_id: 42,
        status: OrderStatus::Paid,
    })
    .await;

    let error = result.expect_err("a second active order must be rejected");
    assert!(db::is_unique_violation(&error), "{error}");

    Ok(())
}

#[laravel::test]
async fn an_expired_order_frees_the_user_to_order_again(_app: Application) -> laravel::Result<()> {
    let item = FlashSaleItem::factory().create().await?;

    create!(FlashSaleOrder::factory() {
        flash_sale_item_id: item.id,
        user_id: 42,
        status: OrderStatus::Expired,
    })
    .await?;

    let order = create!(FlashSaleOrder::factory() {
        flash_sale_item_id: item.id,
        user_id: 42,
    })
    .await?;

    assert_eq!(order.status, OrderStatus::Pending);

    Ok(())
}

#[laravel::test]
async fn order_relationships_load_only_when_asked(_app: Application) -> laravel::Result<()> {
    let created = FlashSaleOrder::factory().create().await?;

    let plain = FlashSaleOrder::find_or_fail(created.id).await?;
    assert!(plain.flash_sale_item.try_loaded().is_none());

    let loaded = FlashSaleOrder::query()
        .with(FlashSaleOrder::flash_sale_item)
        .find_or_fail(created.id)
        .await?;
    assert_eq!(loaded.flash_sale_item.id, created.flash_sale_item_id);

    Ok(())
}

#[laravel::test]
async fn order_status_is_stored_in_upper_case(app: Application) -> laravel::Result<()> {
    let order = FlashSaleOrder::factory().create().await?;

    app.assert_database_has(
        "flash_sale_orders",
        json!({ "id": order.id.to_string(), "status": "PENDING" }),
    )
    .await;

    Ok(())
}

#[test]
fn only_pending_orders_can_change_status() {
    use OrderStatus::*;

    for from in [Pending, Paid, Expired] {
        for to in [Pending, Paid, Expired] {
            let expected = matches!((from, to), (Pending, Paid) | (Pending, Expired));
            assert_eq!(from.can_transition_to(to), expected, "{from:?} -> {to:?}");
        }
    }
}
