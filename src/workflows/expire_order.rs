use laravel::config::Section;
use laravel::queue::Queueable;
use laravel::str::Uuid;
use laravel::workflow::{Run, workflow};

use crate::config::flash_sale::FlashSaleConfig;

#[derive(Clone, Debug, Queueable)]
pub struct ExpireOrderWorkflow {
    pub order_id: Uuid,
}

#[workflow(name = "flash_sales.expire_order")]
impl ExpireOrderWorkflow {
    async fn handle(self, run: &Run, config: Section<FlashSaleConfig>) -> laravel::Result<()> {
        run.sleep(config.payment_ttl).await?;

        // ExpiryService::expire(self.order_id) is wired in FLASH-05...
        run.step("expire", async { Ok(()) }).await?;

        Ok(())
    }
}
