use laravel::db::{self, AnyTransaction};

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("flash_sale_items", |table| {
            table.id();
            table.string("sku").length(64).unique();
            table.string("name");
            table.big_integer("original_price");
            table.big_integer("flash_price");
            table.integer("total_stock");
            table.integer("available_stock");
            table.small_integer("max_qty_per_user").default(1);
            table.timestamp("starts_at");
            table.timestamp("ends_at");
            table.timestamp("created_at").use_current();
            table.timestamp("updated_at").use_current();

            table.index(["starts_at", "ends_at"]);

            table.check(
                "flash_sale_items_price_check",
                db::raw!("original_price > 0 AND flash_price > 0 AND flash_price <= original_price"),
            );
            table.check(
                "flash_sale_items_stock_check",
                db::raw!("total_stock >= 0 AND available_stock >= 0 AND available_stock <= total_stock"),
            );
            table.check(
                "flash_sale_items_max_qty_check",
                db::raw!("max_qty_per_user BETWEEN 1 AND 10"),
            );
            table.check(
                "flash_sale_items_window_check",
                db::raw!("ends_at > starts_at"),
            );
        })
        .await
}
