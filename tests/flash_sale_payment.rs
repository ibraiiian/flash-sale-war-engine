use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use app::models::{FlashSaleItem, FlashSaleOrder, OrderStatus};
use app::support::Rupiah;
use laravel::db;
use laravel::model::create;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;

#[laravel::test]
async fn paying_a_pending_order_marks_it_paid_without_touching_stock(app: Application) -> laravel::Result<()> {
    let item = create!(FlashSaleItem::factory() {
        total_stock: 10,
        available_stock: 9,
        flash_price: Rupiah(500_000),
    })
    .await?;

    let order = create!(FlashSaleOrder::factory() {
        flash_sale_item_id: item.id,
        user_id: 42,
        quantity: 1,
        unit_price: Rupiah(500_000),
        total_amount: Rupiah(500_000),
        status: OrderStatus::Pending,
        expires_at: laravel::now() + 5.minutes(),
    })
    .await?;

    let response = app
        .post(format!("/api/v1/flash-sales/orders/{}/pay", order.id))
        .header("x-user-id", "42")
        .json(json!({ "payment_ref": "SIM-PAY-abc12345" }))
        .await;

    response.assert_ok().assert_json_matches(|json| {
        json.scope("data", |data| {
            data.equals("order_id", order.id.to_string())
                .equals("status", "PAID")
                .equals("quantity", 1)
                .equals("total_amount", 500_000_i64)
                .equals("payment_ref", "SIM-PAY-abc12345")
                .has("paid_at")
                .has("expires_at")
        })
    });

    assert!(
        response.json()["data"]["paid_at"]
            .as_str()
            .is_some_and(|ts| ts.ends_with('Z'))
    );

    let updated = FlashSaleOrder::find_or_fail(order.id).await?;
    assert_eq!(updated.status, OrderStatus::Paid);
    assert!(updated.paid_at.is_some());
    assert_eq!(updated.payment_ref.as_deref(), Some("SIM-PAY-abc12345"));

    // Stock was reserved at checkout and must remain untouched on payment...
    let refreshed_item = FlashSaleItem::find_or_fail(item.id).await?;
    assert_eq!(refreshed_item.available_stock, 9);

    Ok(())
}

#[laravel::test]
async fn repeating_pay_with_same_payment_ref_is_idempotent(app: Application) -> laravel::Result<()> {
    let order = create!(FlashSaleOrder::factory() {
        user_id: 11,
        status: OrderStatus::Pending,
        expires_at: laravel::now() + 5.minutes(),
    })
    .await?;

    let first = app
        .post(format!("/api/v1/flash-sales/orders/{}/pay", order.id))
        .header("x-user-id", "11")
        .json(json!({ "payment_ref": "SIM-PAY-idemp001" }))
        .await;
    first.assert_ok();

    let second = app
        .post(format!("/api/v1/flash-sales/orders/{}/pay", order.id))
        .header("x-user-id", "11")
        .json(json!({ "payment_ref": "SIM-PAY-idemp001" }))
        .await;
    second.assert_ok();

    assert_eq!(first.json(), second.json());

    Ok(())
}

#[laravel::test]
async fn repeating_pay_with_different_payment_ref_returns_409_order_already_paid(
    app: Application,
) -> laravel::Result<()> {
    let order = create!(FlashSaleOrder::factory() {
        user_id: 12,
        status: OrderStatus::Pending,
        expires_at: laravel::now() + 5.minutes(),
    })
    .await?;

    app.post(format!("/api/v1/flash-sales/orders/{}/pay", order.id))
        .header("x-user-id", "12")
        .json(json!({ "payment_ref": "SIM-PAY-first001" }))
        .await
        .assert_ok();

    app.post(format!("/api/v1/flash-sales/orders/{}/pay", order.id))
        .header("x-user-id", "12")
        .json(json!({ "payment_ref": "SIM-PAY-second02" }))
        .await
        .assert_status(409)
        .assert_json(json!({
            "error": { "code": "ORDER_ALREADY_PAID" }
        }));

    let stored = FlashSaleOrder::find_or_fail(order.id).await?;
    assert_eq!(stored.payment_ref.as_deref(), Some("SIM-PAY-first001"));

    Ok(())
}

#[laravel::test]
async fn paying_another_users_or_missing_order_returns_404_not_403(app: Application) -> laravel::Result<()> {
    let order = create!(FlashSaleOrder::factory() {
        user_id: 100,
        status: OrderStatus::Pending,
        expires_at: laravel::now() + 5.minutes(),
    })
    .await?;

    app.post(format!("/api/v1/flash-sales/orders/{}/pay", order.id))
        .header("x-user-id", "200")
        .json(json!({ "payment_ref": "SIM-PAY-other001" }))
        .await
        .assert_not_found()
        .assert_json(json!({
            "error": { "code": "ORDER_NOT_FOUND" }
        }));

    app.post(format!("/api/v1/flash-sales/orders/{}/pay", laravel::str::uuid7()))
        .header("x-user-id", "100")
        .json(json!({ "payment_ref": "SIM-PAY-missing1" }))
        .await
        .assert_not_found()
        .assert_json(json!({
            "error": { "code": "ORDER_NOT_FOUND" }
        }));

    // Owner's order must remain untouched...
    assert_eq!(
        FlashSaleOrder::find_or_fail(order.id).await?.status,
        OrderStatus::Pending
    );

    Ok(())
}

#[laravel::test]
async fn invalid_order_id_uuid_returns_422_without_hitting_the_database(app: Application) {
    let query_count = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&query_count);

    db::listen(move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
    });

    let response = app
        .post("/api/v1/flash-sales/orders/not-a-uuid/pay")
        .header("x-user-id", "1")
        .json(json!({ "payment_ref": "SIM-PAY-valid001" }))
        .await;

    response.assert_unprocessable().assert_json_matches(|json| {
        json.scope("error", |error| {
            error
                .equals("code", "VALIDATION_FAILED")
                .has("message")
                .scope("details", |details| details.has("order_id"))
        })
    });

    assert_eq!(query_count.load(Ordering::SeqCst), 0);
}

#[laravel::test]
async fn paying_expired_or_past_deadline_pending_order_returns_410_without_mutating_status(
    app: Application,
) -> laravel::Result<()> {
    let db_now = db::query!("SELECT timezone('UTC', now())")
        .scalar::<Timestamp>()
        .await?
        .ok_or_else(|| laravel::Error::msg("could not read database clock"))?;

    let expired_order = create!(FlashSaleOrder::factory() {
        user_id: 50,
        status: OrderStatus::Expired,
        expires_at: db_now - 1.minutes(),
    })
    .await?;

    app.post(format!("/api/v1/flash-sales/orders/{}/pay", expired_order.id))
        .header("x-user-id", "50")
        .json(json!({ "payment_ref": "SIM-PAY-exp00001" }))
        .await
        .assert_status(410)
        .assert_json(json!({
            "error": { "code": "ORDER_EXPIRED" }
        }));

    // PENDING whose expires_at is in the past (worker has not run yet)...
    let overdue_pending = create!(FlashSaleOrder::factory() {
        user_id: 51,
        status: OrderStatus::Pending,
        expires_at: db_now - 1.seconds(),
    })
    .await?;

    app.post(format!("/api/v1/flash-sales/orders/{}/pay", overdue_pending.id))
        .header("x-user-id", "51")
        .json(json!({ "payment_ref": "SIM-PAY-exp00002" }))
        .await
        .assert_status(410)
        .assert_json(json!({
            "error": { "code": "ORDER_EXPIRED" }
        }));

    let stored_overdue = FlashSaleOrder::find_or_fail(overdue_pending.id).await?;
    assert_eq!(stored_overdue.status, OrderStatus::Pending);
    assert!(stored_overdue.paid_at.is_none());

    // Exact boundary: expires_at == now() is NOT > now(), so pay must reject with 410...
    let boundary_pending = create!(FlashSaleOrder::factory() {
        user_id: 52,
        status: OrderStatus::Pending,
        expires_at: db_now,
    })
    .await?;

    app.post(format!("/api/v1/flash-sales/orders/{}/pay", boundary_pending.id))
        .header("x-user-id", "52")
        .json(json!({ "payment_ref": "SIM-PAY-exp00003" }))
        .await
        .assert_status(410)
        .assert_json(json!({
            "error": { "code": "ORDER_EXPIRED" }
        }));

    assert_eq!(
        FlashSaleOrder::find_or_fail(boundary_pending.id).await?.status,
        OrderStatus::Pending
    );

    Ok(())
}

#[laravel::test]
async fn reusing_payment_ref_on_a_different_order_returns_409_payment_ref_conflict(
    app: Application,
) -> laravel::Result<()> {
    let first = create!(FlashSaleOrder::factory() {
        user_id: 60,
        status: OrderStatus::Pending,
        expires_at: laravel::now() + 5.minutes(),
    })
    .await?;

    let second = create!(FlashSaleOrder::factory() {
        user_id: 61,
        status: OrderStatus::Pending,
        expires_at: laravel::now() + 5.minutes(),
    })
    .await?;

    app.post(format!("/api/v1/flash-sales/orders/{}/pay", first.id))
        .header("x-user-id", "60")
        .json(json!({ "payment_ref": "SIM-PAY-shared01" }))
        .await
        .assert_ok();

    app.post(format!("/api/v1/flash-sales/orders/{}/pay", second.id))
        .header("x-user-id", "61")
        .json(json!({ "payment_ref": "SIM-PAY-shared01" }))
        .await
        .assert_status(409)
        .assert_json(json!({
            "error": { "code": "PAYMENT_REF_CONFLICT" }
        }));

    let stored_second = FlashSaleOrder::find_or_fail(second.id).await?;
    assert_eq!(stored_second.status, OrderStatus::Pending);
    assert!(stored_second.payment_ref.is_none());

    Ok(())
}

#[laravel::test]
async fn payment_validates_auth_content_type_and_payment_ref_format(app: Application) -> laravel::Result<()> {
    let order = create!(FlashSaleOrder::factory() {
        user_id: 70,
        status: OrderStatus::Pending,
        expires_at: laravel::now() + 5.minutes(),
    })
    .await?;

    app.post(format!("/api/v1/flash-sales/orders/{}/pay", order.id))
        .json(json!({ "payment_ref": "SIM-PAY-valid001" }))
        .await
        .assert_unauthorized()
        .assert_json(json!({ "error": { "code": "UNAUTHENTICATED" } }));

    app.post(format!("/api/v1/flash-sales/orders/{}/pay", order.id))
        .header("x-user-id", "70")
        .header("content-type", "text/plain")
        .body(r#"{"payment_ref":"SIM-PAY-valid001"}"#)
        .await
        .assert_status(415)
        .assert_json(json!({ "error": { "code": "UNSUPPORTED_MEDIA_TYPE" } }));

    let too_long = "A".repeat(65);
    let invalid_bodies = [
        json!({}),
        json!({ "payment_ref": "short" }),
        json!({ "payment_ref": too_long }),
        json!({ "payment_ref": "SIM PAY 123" }),
        json!({ "payment_ref": "SIM-PAY-é12345" }),
        json!({ "payment_ref": "SIM-PAY-valid001", "extra": true }),
    ];

    for body in invalid_bodies {
        app.post(format!("/api/v1/flash-sales/orders/{}/pay", order.id))
            .header("x-user-id", "70")
            .json(body)
            .await
            .assert_unprocessable()
            .assert_json(json!({ "error": { "code": "VALIDATION_FAILED" } }));
    }

    Ok(())
}
