use laravel::config::Section;
use laravel::time::ExactDuration;

#[derive(Clone, Debug, Section)]
pub struct FlashSaleConfig {
    #[env("PAYMENT_TTL_SECONDS", seconds, default = 300)]
    pub payment_ttl: ExactDuration,

    #[env("SWEEPER_INTERVAL_SECONDS", seconds, default = 30)]
    pub sweeper_interval: ExactDuration,
}
