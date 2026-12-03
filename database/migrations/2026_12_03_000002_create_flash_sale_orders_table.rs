use laravel::db::{self, AnyTransaction};

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("flash_sale_orders", |table| {
            table.uuid("id").primary();
            table.foreign_id("flash_sale_item_id").constrained().restrict_on_delete();
            table.big_integer("user_id");
            table.small_integer("quantity");
            table.big_integer("unit_price");
            table.big_integer("total_amount");
            table.string("status").length(16);
            table.string("idempotency_key").length(64);
            table.char("request_hash").length(64);
            table.string("payment_ref").length(64).nullable().unique();
            table.timestamp("expires_at");
            table.timestamp("paid_at").nullable();
            table.timestamp("expired_at").nullable();
            table.timestamp("created_at").use_current();
            table.timestamp("updated_at").use_current();

            table
                .unique(["user_id", "idempotency_key"])
                .name("flash_sale_orders_user_idempotency_unique");

            table.check(
                "flash_sale_orders_status_check",
                db::raw!("status IN ('PENDING', 'PAID', 'EXPIRED')"),
            );
            table.check("flash_sale_orders_quantity_check", db::raw!("quantity > 0"));
            table.check(
                "flash_sale_orders_amount_check",
                db::raw!("unit_price > 0 AND total_amount = unit_price * quantity"),
            );
        })
        .await?;

    // The schema builder has no partial indexes, and these two carry the business rules...
    db::query!(
        "CREATE UNIQUE INDEX flash_sale_orders_active_user_item_unique
         ON flash_sale_orders (user_id, flash_sale_item_id)
         WHERE status IN ('PENDING', 'PAID')"
    )
    .statement()
    .await?;

    db::query!(
        "CREATE INDEX flash_sale_orders_pending_expiry_index
         ON flash_sale_orders (expires_at)
         WHERE status = 'PENDING'"
    )
    .statement()
    .await?;

    Ok(())
}
