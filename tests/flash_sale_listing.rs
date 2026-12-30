use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use app::models::{FlashSaleItem, FlashSaleOrder};
use app::seeders::{self, BENCHMARK_SKU};
use app::support::Rupiah;
use laravel::db;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::time::Timestamp;

#[laravel::test]
async fn seeding_twice_is_idempotent_and_resets_stock_and_orders(app: Application) -> laravel::Result<()> {
    app.command("seed").await.assert_successful();
    app.assert_database_count("flash_sale_items", 5).await;

    let mut bench = FlashSaleItem::first_where(FlashSaleItem::sku.eq(BENCHMARK_SKU))
        .await?
        .ok_or_else(|| laravel::Error::msg("benchmark item missing after seed"))?;
    assert_eq!(bench.total_stock, 100);
    assert_eq!(bench.available_stock, 100);

    update!(bench { available_stock: 42 }).await?;
    create!(FlashSaleOrder::factory() {
        flash_sale_item_id: bench.id,
        user_id: 99,
    })
    .await?;
    app.assert_database_count("flash_sale_orders", 1).await;

    app.command("seed").await.assert_successful();
    app.assert_database_count("flash_sale_items", 5).await;
    app.assert_database_count("flash_sale_orders", 0).await;

    let reset = FlashSaleItem::first_where(FlashSaleItem::sku.eq(BENCHMARK_SKU))
        .await?
        .ok_or_else(|| laravel::Error::msg("benchmark item missing after second seed"))?;
    assert_eq!(reset.available_stock, 100);

    Ok(())
}

#[laravel::test]
async fn seed_reset_bench_only_resets_benchmark_item(app: Application) -> laravel::Result<()> {
    app.command("seed").await.assert_successful();

    let mut bench = FlashSaleItem::first_where(FlashSaleItem::sku.eq(BENCHMARK_SKU))
        .await?
        .ok_or_else(|| laravel::Error::msg("benchmark item missing"))?;
    let mut iphone = FlashSaleItem::first_where(FlashSaleItem::sku.eq("FS-IPHONE-001"))
        .await?
        .ok_or_else(|| laravel::Error::msg("iphone item missing"))?;

    update!(bench { available_stock: 5 }).await?;
    update!(iphone { available_stock: 10 }).await?;

    create!(FlashSaleOrder::factory() {
        flash_sale_item_id: bench.id,
        user_id: 1,
    })
    .await?;
    let kept_order = create!(FlashSaleOrder::factory() {
        flash_sale_item_id: iphone.id,
        user_id: 2,
    })
    .await?;

    app.command("seed --reset-bench").await.assert_successful();

    let bench_after = FlashSaleItem::find_or_fail(bench.id).await?;
    let iphone_after = FlashSaleItem::find_or_fail(iphone.id).await?;

    assert_eq!(bench_after.available_stock, 100);
    assert_eq!(iphone_after.available_stock, 10);
    app.assert_database_count("flash_sale_orders", 1).await;
    app.assert_model_exists(&kept_order).await;

    app.command("seed --reset-bench --bench-stock=200")
        .await
        .assert_successful();
    let bench_restocked = FlashSaleItem::find_or_fail(bench.id).await?;
    assert_eq!(
        (bench_restocked.total_stock, bench_restocked.available_stock),
        (200, 200)
    );

    Ok(())
}

#[laravel::test]
async fn listing_requires_a_valid_positive_x_user_id_header(app: Application) {
    app.get("/api/v1/flash-sales")
        .await
        .assert_unauthorized()
        .assert_json(json!({
            "error": {
                "code": "UNAUTHENTICATED",
            }
        }));

    for invalid in ["", "abc", "0", "-7"] {
        app.get("/api/v1/flash-sales")
            .header("x-user-id", invalid)
            .await
            .assert_unauthorized()
            .assert_json(json!({
                "error": {
                    "code": "UNAUTHENTICATED",
                }
            }));
    }
}

#[laravel::test]
async fn listing_defaults_to_active_items_sorted_by_starts_at_and_id(app: Application) -> laravel::Result<()> {
    app.seed(seeders::flash_sales).await;

    let response = app.get("/api/v1/flash-sales").header("x-user-id", "42").await;

    response
        .assert_ok()
        .assert_json_count_at("data", 3)
        .assert_json(json!({
            "data": [
                { "sku": BENCHMARK_SKU, "available_stock": 100, "sale_status": "ACTIVE" },
                { "sku": "FS-PS5-001", "available_stock": 0, "sale_status": "ACTIVE" },
                { "sku": "FS-IPHONE-001", "available_stock": 50, "sale_status": "ACTIVE" },
            ],
            "meta": {
                "page": 1,
                "per_page": 20,
                "total": 3,
            }
        }))
        .assert_json_matches(|json| {
            json.first("data", |item| {
                item.has("id")
                    .equals("sku", BENCHMARK_SKU)
                    .equals("name", "Flash Sale Benchmark Item")
                    .equals("original_price", 2_000_000_i64)
                    .equals("flash_price", 999_000_i64)
                    .equals("total_stock", 100)
                    .equals("available_stock", 100)
                    .equals("max_qty_per_user", 1)
                    .has("starts_at")
                    .has("ends_at")
                    .equals("sale_status", "ACTIVE")
                    .missing("created_at")
                    .missing("updated_at")
            })
            .has("meta")
            .etc()
        });

    let payload = response.json();
    assert!(payload["data"][0]["original_price"].is_i64());
    assert!(payload["data"][0]["flash_price"].is_i64());
    assert!(
        payload["data"][0]["starts_at"]
            .as_str()
            .is_some_and(|ts| ts.ends_with('Z'))
    );
    assert!(
        payload["data"][0]["ends_at"]
            .as_str()
            .is_some_and(|ts| ts.ends_with('Z'))
    );

    Ok(())
}

#[laravel::test]
async fn listing_filters_upcoming_and_all_statuses(app: Application) {
    app.seed(seeders::flash_sales).await;

    app.get("/api/v1/flash-sales?status=upcoming")
        .header("x-user-id", "1")
        .await
        .assert_ok()
        .assert_json_count_at("data", 1)
        .assert_json(json!({
            "data": [
                { "sku": "FS-MACBOOK-001", "sale_status": "UPCOMING" },
            ],
            "meta": { "page": 1, "per_page": 20, "total": 1 }
        }));

    app.get("/api/v1/flash-sales?status=all")
        .header("x-user-id", "1")
        .await
        .assert_ok()
        .assert_json_count_at("data", 5)
        .assert_json(json!({
            "data": [
                { "sku": "FS-AIRPODS-001", "sale_status": "ENDED" },
                { "sku": BENCHMARK_SKU, "sale_status": "ACTIVE" },
                { "sku": "FS-PS5-001", "sale_status": "ACTIVE" },
                { "sku": "FS-IPHONE-001", "sale_status": "ACTIVE" },
                { "sku": "FS-MACBOOK-001", "sale_status": "UPCOMING" },
            ],
            "meta": { "page": 1, "per_page": 20, "total": 5 }
        }));
}

#[laravel::test]
async fn listing_rejects_invalid_query_parameters_with_422_and_field_details(app: Application) {
    let cases = [
        ("per_page=0", "per_page"),
        ("per_page=101", "per_page"),
        ("per_page=999", "per_page"),
        ("per_page=abc", "per_page"),
        ("page=0", "page"),
        ("page=-1", "page"),
        ("page=abc", "page"),
        ("status=foo", "status"),
        ("status=", "status"),
    ];

    for (query, field) in cases {
        let response = app
            .get(format!("/api/v1/flash-sales?{query}"))
            .header("x-user-id", "1")
            .await;

        response.assert_unprocessable().assert_json(json!({
            "error": {
                "code": "VALIDATION_FAILED",
            }
        }));

        let payload = response.json();
        assert!(
            payload["error"]["details"][field]
                .as_array()
                .is_some_and(|messages| !messages.is_empty()),
            "expected field error on `{field}` for query `{query}`, got: {payload}"
        );
    }

    let combined = app
        .get("/api/v1/flash-sales?status=foo&page=0&per_page=101")
        .header("x-user-id", "1")
        .await;

    combined.assert_unprocessable().assert_json_matches(|json| {
        json.scope("error", |error| {
            error
                .equals("code", "VALIDATION_FAILED")
                .has("message")
                .scope("details", |details| details.has("status").has("page").has("per_page"))
        })
    });
}

#[laravel::test]
async fn listing_paginates_stably_and_handles_empty_results(app: Application) {
    app.get("/api/v1/flash-sales")
        .header("x-user-id", "1")
        .await
        .assert_ok()
        .assert_exact_json(json!({
            "data": [],
            "meta": { "page": 1, "per_page": 20, "total": 0 }
        }));

    app.seed(seeders::flash_sales).await;

    app.get("/api/v1/flash-sales?status=all&page=1&per_page=2")
        .header("x-user-id", "1")
        .await
        .assert_ok()
        .assert_json_count_at("data", 2)
        .assert_json(json!({
            "data": [
                { "sku": "FS-AIRPODS-001" },
                { "sku": BENCHMARK_SKU },
            ],
            "meta": { "page": 1, "per_page": 2, "total": 5 }
        }));

    app.get("/api/v1/flash-sales?status=all&page=3&per_page=2")
        .header("x-user-id", "1")
        .await
        .assert_ok()
        .assert_json_count_at("data", 1)
        .assert_json(json!({
            "data": [
                { "sku": "FS-MACBOOK-001" },
            ],
            "meta": { "page": 3, "per_page": 2, "total": 5 }
        }));

    app.get("/api/v1/flash-sales?status=all&page=9&per_page=2")
        .header("x-user-id", "1")
        .await
        .assert_ok()
        .assert_exact_json(json!({
            "data": [],
            "meta": { "page": 9, "per_page": 2, "total": 5 }
        }));
}

#[laravel::test]
async fn sale_window_boundaries_are_inclusive_at_starts_at_and_ends_at(app: Application) -> laravel::Result<()> {
    let db_now = db::query!("SELECT timezone('UTC', now())")
        .scalar::<Timestamp>()
        .await?
        .ok_or_else(|| laravel::Error::msg("could not read database clock"))?;

    let starts_now = create!(FlashSaleItem::factory() {
        sku: "FS-BOUND-START",
        original_price: Rupiah(100_000),
        flash_price: Rupiah(50_000),
        starts_at: db_now,
        ends_at: db_now + 1.hours(),
    })
    .await?;

    let ends_now = create!(FlashSaleItem::factory() {
        sku: "FS-BOUND-END",
        original_price: Rupiah(100_000),
        flash_price: Rupiah(50_000),
        starts_at: db_now - 1.hours(),
        ends_at: db_now,
    })
    .await?;

    create!(FlashSaleItem::factory() {
        sku: "FS-JUST-UPCOMING",
        original_price: Rupiah(100_000),
        flash_price: Rupiah(50_000),
        starts_at: db_now + 1.seconds(),
        ends_at: db_now + 1.hours(),
    })
    .await?;

    create!(FlashSaleItem::factory() {
        sku: "FS-JUST-ENDED",
        original_price: Rupiah(100_000),
        flash_price: Rupiah(50_000),
        starts_at: db_now - 1.hours(),
        ends_at: db_now - 1.seconds(),
    })
    .await?;

    app.get("/api/v1/flash-sales")
        .header("x-user-id", "1")
        .await
        .assert_ok()
        .assert_json_count_at("data", 2)
        .assert_json(json!({
            "data": [
                { "id": ends_now.id, "sku": "FS-BOUND-END", "sale_status": "ACTIVE" },
                { "id": starts_now.id, "sku": "FS-BOUND-START", "sale_status": "ACTIVE" },
            ],
            "meta": { "page": 1, "per_page": 20, "total": 2 }
        }));

    Ok(())
}

#[laravel::test]
async fn db_seed_command_seeds_idempotently(app: Application) {
    app.command("db:seed --force").await.assert_successful();
    app.command("db:seed --force").await.assert_successful();
    app.assert_database_count("flash_sale_items", 5).await;
}

#[laravel::test]
async fn listing_breaks_starts_at_ties_by_ascending_id(app: Application) -> laravel::Result<()> {
    let now = laravel::now().timestamp();

    let first = create!(FlashSaleItem::factory() {
        sku: "FS-TIE-B",
        starts_at: now - 10.minutes(),
        ends_at: now + 1.hours(),
    })
    .await?;

    let second = create!(FlashSaleItem::factory() {
        sku: "FS-TIE-A",
        starts_at: now - 10.minutes(),
        ends_at: now + 1.hours(),
    })
    .await?;

    assert!(first.id < second.id);

    app.get("/api/v1/flash-sales")
        .header("x-user-id", "1")
        .await
        .assert_ok()
        .assert_json(json!({
            "data": [
                { "id": first.id, "sku": "FS-TIE-B" },
                { "id": second.id, "sku": "FS-TIE-A" },
            ],
            "meta": { "page": 1, "per_page": 20, "total": 2 }
        }));

    Ok(())
}

#[laravel::test]
async fn listing_executes_exactly_two_database_queries_per_request(app: Application) {
    app.seed(seeders::flash_sales).await;

    let query_count = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&query_count);

    db::listen(move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
    });

    app.get("/api/v1/flash-sales?status=all")
        .header("x-user-id", "1")
        .await
        .assert_ok()
        .assert_json_count_at("data", 5);

    assert_eq!(query_count.load(Ordering::SeqCst), 2);
}
