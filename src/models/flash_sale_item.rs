use laravel::model::{Faker, IntoCreate, create, factory, model};
use laravel::prelude::*;
use laravel::time::Timestamp;

use crate::support::Rupiah;

/// Columns are typed tokens checked at compile time:
///
/// ```
/// use app::models::FlashSaleItem;
/// use laravel::prelude::*;
///
/// let _ = FlashSaleItem::query().filter(FlashSaleItem::available_stock.gt(0));
/// ```
///
/// A misspelled column does not compile:
///
/// ```compile_fail
/// use app::models::FlashSaleItem;
/// use laravel::prelude::*;
///
/// let _ = FlashSaleItem::query().filter(FlashSaleItem::available_stok.gt(0));
/// ```
///
/// Neither does comparing a column with a value of the wrong type:
///
/// ```compile_fail
/// use app::models::FlashSaleItem;
/// use laravel::prelude::*;
///
/// let _ = FlashSaleItem::query().filter(FlashSaleItem::available_stock.gt("banyak"));
/// ```
#[model]
pub struct FlashSaleItem {
    pub id: i64,
    pub sku: String,
    pub name: String,
    pub original_price: Rupiah,
    pub flash_price: Rupiah,
    pub total_stock: i32,
    pub available_stock: i32,
    #[default]
    pub max_qty_per_user: i16,
    pub starts_at: Timestamp,
    pub ends_at: Timestamp,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[factory(FlashSaleItem)]
pub struct FlashSaleItemFactory;

impl FlashSaleItemFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<FlashSaleItem> {
        create!(FlashSaleItem {
            sku: format!("FS-{}", fake.unique().alphanumeric(10)),
            name: fake.words(3),
            original_price: Rupiah(2_000_000),
            flash_price: Rupiah(999_000),
            total_stock: 100,
            available_stock: 100,
            starts_at: laravel::now() - 1.hours(),
            ends_at: laravel::now() + 1.hours(),
        })
    }

    pub fn stock(self, stock: i32) -> Self {
        self.state(move |item, _| item.total_stock(stock).available_stock(stock))
    }
}
