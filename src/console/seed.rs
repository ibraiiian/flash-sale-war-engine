use laravel::console::{Console, command};

use crate::seeders;

/// Seed deterministic flash sale items or reset the benchmark item.
#[command("seed")]
pub async fn seed(
    /// Reset only the benchmark item (FS-BENCH-001) and clear its orders.
    #[arg(long)]
    reset_bench: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    if reset_bench {
        seeders::reset_benchmark_item().await?;
        console.success(format!(
            "Reset benchmark item {} (stock 100, orders cleared).",
            seeders::BENCHMARK_SKU
        ));
    } else {
        seeders::flash_sales().await?;
        console.success("Seeded 5 flash sale items.");
    }

    Ok(())
}

