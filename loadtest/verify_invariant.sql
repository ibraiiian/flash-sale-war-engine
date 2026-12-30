-- psql -v expected_stock=0 -v expected_orders=100 -f loadtest/verify_invariant.sql
\set ON_ERROR_STOP on
\set QUIET on

SELECT set_config('bench.expected_stock', :'expected_stock', false),
       set_config('bench.expected_orders', :'expected_orders', false) \g /dev/null

CREATE TEMP TABLE bench_result AS
SELECT item.total_stock,
       item.available_stock,
       COALESCE(SUM(orders.quantity) FILTER (WHERE orders.status IN ('PENDING', 'PAID')), 0) AS reserved_or_sold,
       item.total_stock - item.available_stock
           - COALESCE(SUM(orders.quantity) FILTER (WHERE orders.status IN ('PENDING', 'PAID')), 0) AS difference,
       COUNT(orders.id) AS orders,
       COUNT(orders.id) - COUNT(DISTINCT (orders.user_id, orders.idempotency_key)) FILTER (WHERE orders.id IS NOT NULL)
           AS duplicate_keys
  FROM flash_sale_items item
  LEFT JOIN flash_sale_orders orders ON orders.flash_sale_item_id = item.id
 WHERE item.sku = 'FS-BENCH-001'
 GROUP BY item.id;

TABLE bench_result;

DO $$
DECLARE
    result bench_result;
BEGIN
    SELECT * INTO STRICT result FROM bench_result;

    IF result.difference <> 0 THEN
        RAISE EXCEPTION 'stock invariant broken by % units', result.difference;
    END IF;
    IF result.available_stock <> current_setting('bench.expected_stock')::int THEN
        RAISE EXCEPTION 'expected available_stock %, got %', current_setting('bench.expected_stock'), result.available_stock;
    END IF;
    IF result.orders <> current_setting('bench.expected_orders')::int THEN
        RAISE EXCEPTION 'expected % orders, got %', current_setting('bench.expected_orders'), result.orders;
    END IF;
    IF result.duplicate_keys <> 0 THEN
        RAISE EXCEPTION '% orders share an idempotency key', result.duplicate_keys;
    END IF;
END
$$;

\echo 'Invariant OK'
