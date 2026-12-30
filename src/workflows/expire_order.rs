use laravel::config::Section;
use laravel::queue::Queueable;
use laravel::str::Uuid;
use laravel::time::ToSpan;
use laravel::workflow::{self, Run, workflow};

use crate::config::flash_sale::FlashSaleConfig;
use crate::models::OrderStatus;
use crate::services::{ExpireOutcome, ExpiryService};

#[derive(Clone, Debug, Queueable)]
pub struct ExpireOrderWorkflow {
    pub order_id: Uuid,
}

#[derive(Debug, thiserror::Error)]
#[error("order {0} is not due yet on the database clock")]
struct OrderNotDue(Uuid);

#[workflow(name = "flash_sales.expire_order")]
impl ExpireOrderWorkflow {
    async fn handle(self, run: &Run, config: Section<FlashSaleConfig>) -> laravel::Result<()> {
        run.sleep(config.payment_ttl).await?;

        run.step("expire", self.expire())
            .tries(5)
            .backoff([10.seconds(), 30.seconds(), 1.minutes()])
            .await?;

        Ok(())
    }

    async fn failed(self, error: &laravel::Error) {
        tracing::error!(
            order_id = %self.order_id,
            error = %error,
            "Flash sale expiry workflow gave up; the sweeper keeps retrying this order"
        );
    }
}

impl ExpireOrderWorkflow {
    async fn expire(&self) -> laravel::Result<()> {
        if ExpiryService::expire(self.order_id).await? == ExpireOutcome::Skipped(OrderStatus::Pending) {
            let seconds = ExpiryService::seconds_until_due(self.order_id).await?;

            return Err(workflow::retry_after(seconds.seconds(), OrderNotDue(self.order_id)));
        }

        Ok(())
    }
}
