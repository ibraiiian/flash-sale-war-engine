mod flash_sales;

use laravel::db::seeder;

pub use flash_sales::{BENCHMARK_SKU, BENCHMARK_STOCK, flash_sales, reset_benchmark_item};

#[seeder(default, without_events)]
pub async fn database() -> laravel::Result<()> {
    flash_sales().await?;

    Ok(())
}
