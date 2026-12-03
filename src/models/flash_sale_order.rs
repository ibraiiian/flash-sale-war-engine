use laravel::model::{BelongsTo, Faker, IntoCreate, create, factory, model};
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::models::FlashSaleItem;
use crate::support::Rupiah;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum OrderStatus {
    Pending,
    Paid,
    Expired,
}

impl OrderStatus {
    pub fn can_transition_to(self, next: OrderStatus) -> bool {
        matches!(
            (self, next),
            (OrderStatus::Pending, OrderStatus::Paid) | (OrderStatus::Pending, OrderStatus::Expired)
        )
    }
}

#[model]
pub struct FlashSaleOrder {
    pub id: Uuid,
    pub flash_sale_item_id: i64,
    pub user_id: i64,
    pub quantity: i16,
    pub unit_price: Rupiah,
    pub total_amount: Rupiah,
    pub status: OrderStatus,
    #[serde(skip)]
    pub idempotency_key: String,
    #[serde(skip)]
    pub request_hash: String,
    pub payment_ref: Option<String>,
    pub expires_at: Timestamp,
    pub paid_at: Option<Timestamp>,
    pub expired_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub flash_sale_item: BelongsTo<FlashSaleItem>,
}

#[factory(FlashSaleOrder)]
pub struct FlashSaleOrderFactory;

impl FlashSaleOrderFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<FlashSaleOrder> {
        create!(FlashSaleOrder {
            flash_sale_item: FlashSaleItem::factory(),
            user_id: fake.number(1..=1_000_000),
            quantity: 1,
            unit_price: Rupiah(999_000),
            total_amount: Rupiah(999_000),
            status: OrderStatus::Pending,
            idempotency_key: fake.unique().alphanumeric(32),
            request_hash: "0".repeat(64),
            expires_at: laravel::now() + 5.minutes(),
        })
    }
}
