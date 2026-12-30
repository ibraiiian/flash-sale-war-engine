import http from 'k6/http';
import exec from 'k6/execution';
import { Counter } from 'k6/metrics';

const BASE_URL = __ENV.BASE_URL || 'http://127.0.0.1:8000';
const SKU = 'FS-BENCH-001';

export const created = new Counter('checkout_created');
export const soldOut = new Counter('checkout_sold_out');
export const replayed = new Counter('checkout_replayed');
export const busy = new Counter('checkout_503');
export const serverErrors = new Counter('checkout_5xx');
export const unexpected = new Counter('checkout_unexpected');

export const cleanRun = {
    checkout_503: ['count==0'],
    checkout_5xx: ['count==0'],
    checkout_unexpected: ['count==0'],
};

const listing = {
    method: 'GET',
    url: `${BASE_URL}/api/v1/flash-sales?status=active&per_page=100`,
    params: { headers: { 'X-User-Id': '1' }, tags: { name: 'listing' } },
};

export function benchItem() {
    const response = http.get(listing.url, listing.params);

    return response.status === 200 ? response.json('data').find((item) => item.sku === SKU) : undefined;
}

export function requireFreshStock(stock) {
    const item = benchItem();

    if (!item || item.available_stock !== stock || item.total_stock !== stock) {
        exec.test.abort(
            `${SKU} must start with ${stock}/${stock} in stock, got ${JSON.stringify(item)}. ` +
                `Run "seed --reset-bench --bench-stock=${stock}" first.`,
        );
    }

    return { itemId: item.id };
}

export function checkoutRequest(itemId, userId, key) {
    return {
        method: 'POST',
        url: `${BASE_URL}/api/v1/flash-sales/checkout`,
        body: JSON.stringify({ flash_sale_item_id: itemId, quantity: 1 }),
        params: {
            headers: {
                'Content-Type': 'application/json',
                'X-User-Id': String(userId),
                'Idempotency-Key': key,
            },
            tags: { name: 'checkout' },
        },
    };
}

export function countOutcome(response) {
    if (response.status === 201) {
        created.add(1);
    } else if (response.status === 200 && response.headers['Idempotent-Replayed'] === 'true') {
        replayed.add(1);
    } else if (response.status === 409 && response.json('error.code') === 'SOLD_OUT') {
        soldOut.add(1);
    } else if (response.status === 503) {
        busy.add(1);
    } else if (response.status >= 500) {
        serverErrors.add(1);
    } else {
        unexpected.add(1);
        console.error(`unexpected checkout response ${response.status}: ${response.error || response.body}`);
    }
}
