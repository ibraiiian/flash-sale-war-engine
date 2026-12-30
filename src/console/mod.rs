mod expire_stale_orders;
mod inspire;
mod seed;

use laravel::config::Config;
use laravel::schedule::{self, Schedule, Task};

use crate::config::flash_sale::FlashSaleConfig;

#[schedule::tasks]
fn schedule(schedule: &mut Schedule, config: &Config) {
    let sweeper_interval = config.section::<FlashSaleConfig>().sweeper_interval;

    schedule.command("inspire").hourly();

    // Overlapping sweeps are harmless, while a lock left by a killed sweep would stop the safety net...
    every_seconds(schedule.command("orders:expire-stale"), sweeper_interval.as_secs());
    schedule.command("workflow:recover").every_five_minutes();
    schedule.command("workflow:prune").daily();
}

/// Run a task at the closest supported frequency that is at least as often as `seconds`.
fn every_seconds(task: &mut Task, seconds: u64) -> &mut Task {
    match seconds {
        0..=1 => task.every_second(),
        2..=4 => task.every_two_seconds(),
        5..=9 => task.every_five_seconds(),
        10..=14 => task.every_ten_seconds(),
        15..=19 => task.every_fifteen_seconds(),
        20..=29 => task.every_twenty_seconds(),
        30..=59 => task.every_thirty_seconds(),
        _ => task.every_minute(),
    }
}
