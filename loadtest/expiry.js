import http from 'k6/http';
import { check, sleep } from 'k6';
import { Trend } from 'k6/metrics';

import { benchItem, checkoutRequest, cleanRun, countOutcome, requireFreshStock } from './lib.js';

const STOCK = 100;
const TTL_SECONDS = Number(__ENV.PAYMENT_TTL_SECONDS || 10);
const SWEEPER_SECONDS = Number(__ENV.SWEEPER_INTERVAL_SECONDS || 5);
const restockSeconds = new Trend('restock_seconds');

export const options = {
    scenarios: {
        expiry: { executor: 'per-vu-iterations', vus: 1, iterations: 1, maxDuration: '10m' },
    },
    batch: STOCK,
    batchPerHost: STOCK,
    thresholds: {
        ...cleanRun,
        checks: ['rate==1'],
        checkout_created: [`count==${STOCK}`],
    },
};

export function setup() {
    return requireFreshStock(STOCK);
}

export default function ({ itemId }) {
    const buyers = Array.from({ length: STOCK }, (_, index) => index + 1);
    const responses = http.batch(buyers.map((user) => checkoutRequest(itemId, user, crypto.randomUUID())));
    const reservedAt = Date.now();
    const elapsed = () => (Date.now() - reservedAt) / 1000;

    responses.forEach(countOutcome);
    check(benchItem(), { 'every unit is reserved': (item) => item.available_stock === 0 });

    while (elapsed() <= TTL_SECONDS + SWEEPER_SECONDS && benchItem().available_stock < STOCK) {
        sleep(0.25);
    }

    restockSeconds.add(elapsed());
    check(benchItem(), {
        'every unit is back within the TTL plus one sweeper interval': (item) => item.available_stock === STOCK,
    });
}
