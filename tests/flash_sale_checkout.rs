use app::models::{FlashSaleItem, FlashSaleOrder, OrderStatus};
use app::support::Rupiah;
use app::workflows::ExpireOrderWorkflow;
use laravel::db;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::workflow;

fn app_without_debug() -> Application {
    app::testing::configure().with_env("APP_DEBUG", "false").create()
}

fn app_without_workflow_store() -> Application {
    app::testing::configure()
        .with_env("WORKFLOW_STORE", "database")
        .with_env("DB_WORKFLOW_CONNECTION", "missing")
        .create()
}

#[laravel::test]
async fn valid_checkout_creates_pending_order_deducts_stock_and_starts_workflow(
    app: Application,
) -> laravel::Result<()> {
    let workflows = workflow::fake();
    let item = create!(FlashSaleItem::factory() {
        original_price: Rupiah(2_000_000),
        flash_price: Rupiah(750_000),
        total_stock: 10,
        available_stock: 10,
        max_qty_per_user: 2,
    })
    .await?;

    let response = app
        .post("/api/v1/flash-sales/checkout")
        .header("x-user-id", "42")
        .header("idempotency-key", "checkout-valid-001")
        .json(json!({
            "flash_sale_item_id": item.id,
            "quantity": 2,
        }))
        .await;

    response
        .assert_created()
        .assert_header_missing("idempotent-replayed")
        .assert_json_matches(|json| {
            json.scope("data", |data| {
                data.has("order_id")
                    .equals("status", "PENDING")
                    .equals("quantity", 2)
                    .equals("total_amount", 1_500_000_i64)
                    .has("expires_at")
            })
        });

    let order_id_str = response.json()["data"]["order_id"]
        .as_str()
        .ok_or_else(|| laravel::Error::msg("missing order_id in response"))?
        .to_owned();
    let order_id: laravel::str::Uuid = order_id_str.parse()?;

    let refreshed_item = FlashSaleItem::find_or_fail(item.id).await?;
    assert_eq!(refreshed_item.available_stock, 8);

    let order = FlashSaleOrder::find_or_fail(order_id).await?;
    assert_eq!(order.status, OrderStatus::Pending);
    assert_eq!(order.unit_price, Rupiah(750_000));
    assert_eq!(order.total_amount, Rupiah(1_500_000));
    assert_eq!(order.user_id, 42);
    assert!(order.expires_at > order.created_at);

    workflows.assert_started_times::<ExpireOrderWorkflow>(1);
    workflows.assert_started_where::<ExpireOrderWorkflow>(|run| run.order_id == order_id);

    Ok(())
}

#[laravel::test(app = app_without_workflow_store)]
async fn committed_order_is_confirmed_even_when_its_workflow_cannot_start(app: Application) -> laravel::Result<()> {
    let item = FlashSaleItem::factory().stock(5).create().await?;

    app.post("/api/v1/flash-sales/checkout")
        .header("x-user-id", "42")
        .header("idempotency-key", "no-workflow-0001")
        .json(json!({ "flash_sale_item_id": item.id, "quantity": 1 }))
        .await
        .assert_created()
        .assert_json(json!({ "data": { "status": "PENDING" } }));

    assert_eq!(FlashSaleItem::find_or_fail(item.id).await?.available_stock, 4);
    app.assert_database_count("flash_sale_orders", 1).await;

    Ok(())
}

#[laravel::test]
async fn failed_checkout_rolls_back_and_never_starts_workflow(app: Application) -> laravel::Result<()> {
    let workflows = workflow::fake();
    let item = FlashSaleItem::factory().stock(0).create().await?;

    app.post("/api/v1/flash-sales/checkout")
        .header("x-user-id", "42")
        .header("idempotency-key", "sold-out-key-001")
        .json(json!({
            "flash_sale_item_id": item.id,
            "quantity": 1,
        }))
        .await
        .assert_status(409)
        .assert_json(json!({
            "error": { "code": "SOLD_OUT" }
        }));

    app.assert_database_count("flash_sale_orders", 0).await;
    workflows.assert_nothing_started();

    Ok(())
}

#[laravel::test]
async fn replaying_same_idempotency_key_returns_200_without_deducting_stock_again(
    app: Application,
) -> laravel::Result<()> {
    let workflows = workflow::fake();
    let item = FlashSaleItem::factory().stock(5).create().await?;

    let first = app
        .post("/api/v1/flash-sales/checkout")
        .header("x-user-id", "7")
        .header("idempotency-key", "replay-key-0001")
        .json(json!({
            "flash_sale_item_id": item.id,
            "quantity": 1,
        }))
        .await;
    first.assert_created();
    let first_order_id = first.json()["data"]["order_id"]
        .as_str()
        .ok_or_else(|| laravel::Error::msg("missing order_id"))?
        .to_owned();

    // Reversed JSON key order must produce the exact same canonical SHA-256 request_hash...
    let replay = app
        .post("/api/v1/flash-sales/checkout")
        .header("x-user-id", "7")
        .header("idempotency-key", "replay-key-0001")
        .header("content-type", "application/json")
        .body(format!(r#"{{"quantity":1,"flash_sale_item_id":{}}}"#, item.id))
        .await;

    replay
        .assert_ok()
        .assert_header("idempotent-replayed", "true")
        .assert_json(json!({
            "data": {
                "order_id": first_order_id,
                "status": "PENDING",
                "quantity": 1,
            }
        }));

    let refreshed = FlashSaleItem::find_or_fail(item.id).await?;
    assert_eq!(refreshed.available_stock, 4);
    app.assert_database_count("flash_sale_orders", 1).await;
    workflows.assert_started_times::<ExpireOrderWorkflow>(1);

    Ok(())
}

#[laravel::test]
async fn reusing_idempotency_key_with_different_body_returns_422(app: Application) -> laravel::Result<()> {
    let _workflows = workflow::fake();
    let first_item = create!(FlashSaleItem::factory() { max_qty_per_user: 2 }).await?;
    let second_item = FlashSaleItem::factory().create().await?;

    app.post("/api/v1/flash-sales/checkout")
        .header("x-user-id", "10")
        .header("idempotency-key", "reuse-key-00001")
        .json(json!({
            "flash_sale_item_id": first_item.id,
            "quantity": 1,
        }))
        .await
        .assert_created();

    for body in [
        json!({ "flash_sale_item_id": first_item.id, "quantity": 2 }),
        json!({ "flash_sale_item_id": second_item.id, "quantity": 1 }),
        json!({ "flash_sale_item_id": 999_999, "quantity": 1 }),
    ] {
        app.post("/api/v1/flash-sales/checkout")
            .header("x-user-id", "10")
            .header("idempotency-key", "reuse-key-00001")
            .json(body)
            .await
            .assert_unprocessable()
            .assert_json(json!({
                "error": { "code": "IDEMPOTENCY_KEY_REUSED" }
            }));
    }

    Ok(())
}

#[laravel::test]
async fn missing_or_invalid_idempotency_key_returns_400(app: Application) -> laravel::Result<()> {
    let item = FlashSaleItem::factory().create().await?;

    app.post("/api/v1/flash-sales/checkout")
        .header("x-user-id", "1")
        .json(json!({ "flash_sale_item_id": item.id, "quantity": 1 }))
        .await
        .assert_bad_request()
        .assert_json(json!({ "error": { "code": "IDEMPOTENCY_KEY_MISSING" } }));

    let too_long = "a".repeat(65);
    for invalid in ["short", "bad key!", "bad@key123", too_long.as_str()] {
        app.post("/api/v1/flash-sales/checkout")
            .header("x-user-id", "1")
            .header("idempotency-key", invalid)
            .json(json!({ "flash_sale_item_id": item.id, "quantity": 1 }))
            .await
            .assert_bad_request()
            .assert_json(json!({ "error": { "code": "IDEMPOTENCY_KEY_INVALID" } }));
    }

    Ok(())
}

#[laravel::test]
async fn checkout_requires_authentication(app: Application) {
    app.post("/api/v1/flash-sales/checkout")
        .header("idempotency-key", "unauth-key-0001")
        .json(json!({ "flash_sale_item_id": 1, "quantity": 1 }))
        .await
        .assert_unauthorized()
        .assert_json(json!({ "error": { "code": "UNAUTHENTICATED" } }));
}

#[laravel::test]
async fn partial_stock_rejection_preserves_remaining_stock_and_sold_out_key_is_not_cached(
    app: Application,
) -> laravel::Result<()> {
    let workflows = workflow::fake();
    let mut item = create!(FlashSaleItem::factory() {
        total_stock: 5,
        available_stock: 1,
        max_qty_per_user: 2,
    })
    .await?;

    // Requesting 2 when only 1 remains must fail with SOLD_OUT and leave 1 intact...
    app.post("/api/v1/flash-sales/checkout")
        .header("x-user-id", "1")
        .header("idempotency-key", "retry-after-soldout")
        .json(json!({ "flash_sale_item_id": item.id, "quantity": 2 }))
        .await
        .assert_status(409)
        .assert_json(json!({ "error": { "code": "SOLD_OUT" } }));

    assert_eq!(FlashSaleItem::find_or_fail(item.id).await?.available_stock, 1);
    app.assert_database_count("flash_sale_orders", 0).await;
    workflows.assert_nothing_started();

    // Another user can still buy the remaining 1 unit...
    app.post("/api/v1/flash-sales/checkout")
        .header("x-user-id", "2")
        .header("idempotency-key", "user2-buys-last-1")
        .json(json!({ "flash_sale_item_id": item.id, "quantity": 1 }))
        .await
        .assert_created();
    assert_eq!(FlashSaleItem::find_or_fail(item.id).await?.available_stock, 0);

    // After restock, retrying user 1's earlier SOLD_OUT key re-evaluates and succeeds...
    update!(item { available_stock: 2 }).await?;
    app.post("/api/v1/flash-sales/checkout")
        .header("x-user-id", "1")
        .header("idempotency-key", "retry-after-soldout")
        .json(json!({ "flash_sale_item_id": item.id, "quantity": 2 }))
        .await
        .assert_created();

    assert_eq!(FlashSaleItem::find_or_fail(item.id).await?.available_stock, 0);
    workflows.assert_started_times::<ExpireOrderWorkflow>(2);

    Ok(())
}

#[laravel::test]
async fn checkout_rejects_upcoming_and_ended_sales_with_409_sale_not_active(app: Application) -> laravel::Result<()> {
    let workflows = workflow::fake();
    let now = laravel::now();

    let upcoming = create!(FlashSaleItem::factory() {
        starts_at: now.clone() + 1.hours(),
        ends_at: now.clone() + 2.hours(),
    })
    .await?;

    let ended = create!(FlashSaleItem::factory() {
        starts_at: now.clone() - 2.hours(),
        ends_at: now - 1.hours(),
    })
    .await?;

    for (idx, item) in [upcoming, ended].iter().enumerate() {
        app.post("/api/v1/flash-sales/checkout")
            .header("x-user-id", "1")
            .header("idempotency-key", format!("inactive-key-00{idx}"))
            .json(json!({ "flash_sale_item_id": item.id, "quantity": 1 }))
            .await
            .assert_status(409)
            .assert_json(json!({ "error": { "code": "SALE_NOT_ACTIVE" } }));
    }

    app.assert_database_count("flash_sale_orders", 0).await;
    workflows.assert_nothing_started();

    Ok(())
}

#[laravel::test]
async fn active_order_blocks_second_checkout_with_new_key_but_expired_order_allows_new_key(
    app: Application,
) -> laravel::Result<()> {
    let workflows = workflow::fake();
    let item = FlashSaleItem::factory().stock(5).create().await?;

    let created = app
        .post("/api/v1/flash-sales/checkout")
        .header("x-user-id", "77")
        .header("idempotency-key", "first-order-key")
        .json(json!({ "flash_sale_item_id": item.id, "quantity": 1 }))
        .await;
    created.assert_created();

    let first_id: laravel::str::Uuid = created.json()["data"]["order_id"]
        .as_str()
        .ok_or_else(|| laravel::Error::msg("missing order_id"))?
        .parse()?;

    // New key while first order is PENDING -> 409 ALREADY_ORDERED...
    app.post("/api/v1/flash-sales/checkout")
        .header("x-user-id", "77")
        .header("idempotency-key", "second-order-key")
        .json(json!({ "flash_sale_item_id": item.id, "quantity": 1 }))
        .await
        .assert_status(409)
        .assert_json(json!({ "error": { "code": "ALREADY_ORDERED" } }));

    assert_eq!(FlashSaleItem::find_or_fail(item.id).await?.available_stock, 4);

    // Expire the first order...
    let mut first_order = FlashSaleOrder::find_or_fail(first_id).await?;
    update!(first_order {
        status: OrderStatus::Expired
    })
    .await?;

    // Replaying the old key still returns the EXPIRED order...
    app.post("/api/v1/flash-sales/checkout")
        .header("x-user-id", "77")
        .header("idempotency-key", "first-order-key")
        .json(json!({ "flash_sale_item_id": item.id, "quantity": 1 }))
        .await
        .assert_ok()
        .assert_header("idempotent-replayed", "true")
        .assert_json(json!({
            "data": {
                "order_id": first_id.to_string(),
                "status": "EXPIRED",
            }
        }));

    // Using a brand-new key after EXPIRED succeeds with 201...
    app.post("/api/v1/flash-sales/checkout")
        .header("x-user-id", "77")
        .header("idempotency-key", "after-expired-key")
        .json(json!({ "flash_sale_item_id": item.id, "quantity": 1 }))
        .await
        .assert_created()
        .assert_json(json!({ "data": { "status": "PENDING" } }));

    workflows.assert_started_times::<ExpireOrderWorkflow>(2);

    Ok(())
}

#[laravel::test]
async fn checkout_validates_item_not_found_max_qty_input_types_unknown_fields_and_content_type(
    app: Application,
) -> laravel::Result<()> {
    let item = create!(FlashSaleItem::factory() {
        max_qty_per_user: 1,
        total_stock: 10,
        available_stock: 10,
    })
    .await?;

    // Missing item -> 404 ITEM_NOT_FOUND...
    app.post("/api/v1/flash-sales/checkout")
        .header("x-user-id", "1")
        .header("idempotency-key", "missing-item-key")
        .json(json!({ "flash_sale_item_id": 999_999, "quantity": 1 }))
        .await
        .assert_not_found()
        .assert_json(json!({ "error": { "code": "ITEM_NOT_FOUND" } }));

    // quantity > max_qty_per_user -> 422 VALIDATION_FAILED...
    app.post("/api/v1/flash-sales/checkout")
        .header("x-user-id", "1")
        .header("idempotency-key", "exceeds-max-qty1")
        .json(json!({ "flash_sale_item_id": item.id, "quantity": 2 }))
        .await
        .assert_unprocessable()
        .assert_json(json!({ "error": { "code": "VALIDATION_FAILED" } }));

    // Invalid quantity types, bounds, overflow, and unknown fields -> 422...
    let invalid_bodies = [
        json!({ "flash_sale_item_id": item.id, "quantity": 0 }),
        json!({ "flash_sale_item_id": item.id, "quantity": -1 }),
        json!({ "flash_sale_item_id": item.id, "quantity": 11 }),
        json!({ "flash_sale_item_id": item.id, "quantity": 40_000 }),
        json!({ "flash_sale_item_id": item.id, "quantity": "1" }),
        json!({ "flash_sale_item_id": item.id, "quantity": "abc" }),
        json!({ "flash_sale_item_id": item.id, "quantity": 1.5 }),
        json!({ "flash_sale_item_id": item.id, "quantity": 1, "price": 1 }),
    ];

    for (idx, body) in invalid_bodies.into_iter().enumerate() {
        app.post("/api/v1/flash-sales/checkout")
            .header("x-user-id", "1")
            .header("idempotency-key", format!("invalid-body-00{idx}"))
            .json(body)
            .await
            .assert_unprocessable()
            .assert_json(json!({ "error": { "code": "VALIDATION_FAILED" } }));
    }

    // Empty body & malformed JSON -> 422...
    for (idx, raw) in ["", "{broken json"].into_iter().enumerate() {
        app.post("/api/v1/flash-sales/checkout")
            .header("x-user-id", "1")
            .header("idempotency-key", format!("malformed-json-{idx}"))
            .header("content-type", "application/json")
            .body(raw)
            .await
            .assert_unprocessable()
            .assert_json(json!({ "error": { "code": "VALIDATION_FAILED" } }));
    }

    // Non-JSON Content-Type -> 415...
    for content_type in ["text/plain", "application/x-www-form-urlencoded"] {
        app.post("/api/v1/flash-sales/checkout")
            .header("x-user-id", "1")
            .header("idempotency-key", "wrong-ctype-0001")
            .header("content-type", content_type)
            .body(format!(r#"{{"flash_sale_item_id":{},"quantity":1}}"#, item.id))
            .await
            .assert_status(415)
            .assert_json(json!({ "error": { "code": "UNSUPPORTED_MEDIA_TYPE" } }));
    }

    Ok(())
}

#[laravel::test(app = app_without_debug)]
async fn internal_500_errors_never_leak_sql_details_when_debug_is_false(app: Application) -> laravel::Result<()> {
    let item = FlashSaleItem::factory().stock(5).create().await?;

    // Trigger a genuine Postgres error inside the rolled-back test transaction...
    db::query!(
        "CREATE OR REPLACE FUNCTION fail_checkout_for_test() RETURNS trigger AS $$
         BEGIN
             RAISE EXCEPTION 'secret_internal_sql_error_message';
         END;
         $$ LANGUAGE plpgsql;"
    )
    .statement()
    .await?;

    db::query!(
        "CREATE TRIGGER trg_fail_checkout_for_test
         BEFORE UPDATE ON flash_sale_items
         FOR EACH ROW EXECUTE FUNCTION fail_checkout_for_test();"
    )
    .statement()
    .await?;

    let response = app
        .post("/api/v1/flash-sales/checkout")
        .header("x-user-id", "1")
        .header("idempotency-key", "trigger-500-key1")
        .json(json!({ "flash_sale_item_id": item.id, "quantity": 1 }))
        .await;

    response.assert_internal_server_error();
    let body = response.text();
    assert!(!body.contains("secret_internal_sql_error_message"), "leaked: {body}");
    assert!(!body.contains("flash_sale_items"), "leaked: {body}");
    assert!(!body.contains("UPDATE"), "leaked: {body}");

    Ok(())
}

#[laravel::test]
async fn buyer_of_the_last_unit_still_gets_their_order_back_after_the_item_sold_out_and_the_sale_ended(
    app: Application,
) -> laravel::Result<()> {
    let _workflows = workflow::fake();
    let mut item = FlashSaleItem::factory().stock(1).create().await?;
    let checkout = async |key: &str| {
        app.post("/api/v1/flash-sales/checkout")
            .header("x-user-id", "5")
            .header("idempotency-key", key)
            .json(json!({ "flash_sale_item_id": item.id, "quantity": 1 }))
            .await
    };

    checkout("last-unit-0001").await.assert_created();
    checkout("last-unit-0001")
        .await
        .assert_ok()
        .assert_header("idempotent-replayed", "true");
    checkout("last-unit-0002")
        .await
        .assert_status(409)
        .assert_json(json!({ "error": { "code": "ALREADY_ORDERED" } }));

    update!(item {
        ends_at: laravel::now() - 1.minutes()
    })
    .await?;
    app.post("/api/v1/flash-sales/checkout")
        .header("x-user-id", "5")
        .header("idempotency-key", "last-unit-0001")
        .json(json!({ "flash_sale_item_id": item.id, "quantity": 1 }))
        .await
        .assert_ok()
        .assert_header("idempotent-replayed", "true");

    Ok(())
}
