#!/usr/bin/env bash
# Usage: unpaid-order-expires.sh <key suffix> <deadline in seconds>
# Checks out FS-IPHONE-001, leaves the order unpaid, and waits for its stock to return.
set -euo pipefail

key=order-$1
deadline=$2
api=${BASE_URL:-http://127.0.0.1:8000}/api/v1/flash-sales

item() {
    curl -fsS "$api?per_page=100" -H 'X-User-Id: 1' | jq ".data[] | select(.sku == \"FS-IPHONE-001\") | $1"
}

before=$(item .available_stock)
curl -fsS "$api/checkout" \
    -H 'Content-Type: application/json' -H 'X-User-Id: 1' -H "Idempotency-Key: $key" \
    -d "{\"flash_sale_item_id\": $(item .id), \"quantity\": 1}"
echo
[ "$(item .available_stock)" -eq $((before - 1)) ]

for second in $(seq 1 "$deadline"); do
    sleep 1
    if [ "$(item .available_stock)" -eq "$before" ]; then
        echo "Stock returned after ${second}s"
        exit 0
    fi
done

echo "The unpaid order did not return its stock within ${deadline}s" >&2
exit 1
