use laravel::db::{self, seeder, values};
use laravel::model::Model;
use laravel::prelude::*;
use laravel::time::Timestamp;

use crate::models::{FlashSaleItem, FlashSaleOrder};
use crate::support::Rupiah;

pub const BENCHMARK_SKU: &str = "FS-BENCH-001";
pub const BENCHMARK_STOCK: i32 = 100;

struct SeedItem {
    sku: &'static str,
    name: &'static str,
    original_price: i64,
    flash_price: i64,
    total_stock: i32,
    available_stock: i32,
    max_qty_per_user: i16,
    starts_at: Timestamp,
    ends_at: Timestamp,
}

#[seeder(without_events)]
pub async fn flash_sales() -> laravel::Result<()> {
    let now = laravel::now();

    let items = [
        SeedItem {
            sku: "FS-AIRPODS-001",
            name: "AirPods Pro 3",
            original_price: 4_299_000,
            flash_price: 2_499_000,
            total_stock: 100,
            available_stock: 12,
            max_qty_per_user: 2,
            starts_at: (now.clone() - 4.hours()).timestamp(),
            ends_at: (now.clone() - 2.hours()).timestamp(),
        },
        benchmark_item(&now, BENCHMARK_STOCK),
        SeedItem {
            sku: "FS-PS5-001",
            name: "PlayStation 5 Pro",
            original_price: 12_999_000,
            flash_price: 8_999_000,
            total_stock: 20,
            available_stock: 0,
            max_qty_per_user: 1,
            starts_at: (now.clone() - 45.minutes()).timestamp(),
            ends_at: (now.clone() + 1.hours()).timestamp(),
        },
        SeedItem {
            sku: "FS-IPHONE-001",
            name: "iPhone 17 128GB",
            original_price: 18_999_000,
            flash_price: 9_999_000,
            total_stock: 50,
            available_stock: 50,
            max_qty_per_user: 1,
            starts_at: (now.clone() - 30.minutes()).timestamp(),
            ends_at: (now.clone() + 2.hours()).timestamp(),
        },
        SeedItem {
            sku: "FS-MACBOOK-001",
            name: "MacBook Air M5 13-inch",
            original_price: 21_999_000,
            flash_price: 15_999_000,
            total_stock: 30,
            available_stock: 30,
            max_qty_per_user: 2,
            starts_at: (now.clone() + 2.hours()).timestamp(),
            ends_at: (now + 4.hours()).timestamp(),
        },
    ];

    upsert_and_reset(&items).await
}

pub async fn reset_benchmark_item(stock: i32) -> laravel::Result<()> {
    let now = laravel::now();
    let items = [benchmark_item(&now, stock)];

    upsert_and_reset(&items).await
}

fn benchmark_item(now: &laravel::time::ZonedDateTime, stock: i32) -> SeedItem {
    SeedItem {
        sku: BENCHMARK_SKU,
        name: "Flash Sale Benchmark Item",
        original_price: 2_000_000,
        flash_price: 999_000,
        total_stock: stock,
        available_stock: stock,
        max_qty_per_user: 1,
        starts_at: (now.clone() - 1.hours()).timestamp(),
        ends_at: (now.clone() + 1.hours()).timestamp(),
    }
}

async fn upsert_and_reset(items: &[SeedItem]) -> laravel::Result<()> {
    let skus: Vec<&str> = items.iter().map(|item| item.sku).collect();
    let timestamp = laravel::now().timestamp();

    db::transaction(async |_| {
        let item_ids = FlashSaleItem::query()
            .filter(FlashSaleItem::sku.is_in(skus))
            .select_column(FlashSaleItem::id);

        FlashSaleOrder::query()
            .filter(FlashSaleOrder::flash_sale_item_id.is_in(item_ids))
            .delete()
            .await?;

        let rows: Vec<_> = items
            .iter()
            .map(|item| {
                values! {
                    sku: item.sku,
                    name: item.name,
                    original_price: Rupiah(item.original_price),
                    flash_price: Rupiah(item.flash_price),
                    total_stock: item.total_stock,
                    available_stock: item.available_stock,
                    max_qty_per_user: item.max_qty_per_user,
                    starts_at: item.starts_at,
                    ends_at: item.ends_at,
                    created_at: timestamp,
                    updated_at: timestamp,
                }
            })
            .collect();

        // `Model::upsert` limits mixed-type update tuples to 6 columns in laravel-rust 0.1.5...
        db::table(FlashSaleItem::META.table)
            .upsert(
                rows,
                [FlashSaleItem::sku.name()],
                [
                    FlashSaleItem::name.name(),
                    FlashSaleItem::original_price.name(),
                    FlashSaleItem::flash_price.name(),
                    FlashSaleItem::total_stock.name(),
                    FlashSaleItem::available_stock.name(),
                    FlashSaleItem::max_qty_per_user.name(),
                    FlashSaleItem::starts_at.name(),
                    FlashSaleItem::ends_at.name(),
                    FlashSaleItem::updated_at.name(),
                ],
            )
            .await?;

        Ok(())
    })
    .await
}
