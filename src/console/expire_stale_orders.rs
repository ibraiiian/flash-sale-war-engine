use laravel::console::{Console, command};

use crate::services::ExpiryService;

/// Expire overdue PENDING orders and return their stock.
#[command("orders:expire-stale")]
pub async fn expire_stale_orders(console: &mut Console) -> laravel::Result<()> {
    let summary = ExpiryService::expire_stale().await?;

    if summary.failed > 0 {
        return Err(laravel::Error::msg(format!(
            "{} overdue orders could not be expired ({} expired).",
            summary.failed, summary.expired
        )));
    }

    console.success(format!("Expired {} overdue orders.", summary.expired));

    Ok(())
}
