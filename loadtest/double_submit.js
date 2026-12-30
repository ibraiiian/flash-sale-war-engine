import http from 'k6/http';
import { check } from 'k6';

import { checkoutRequest, cleanRun, countOutcome, requireFreshStock } from './lib.js';

const USERS = 200;
const CLICKS = 5;

export const options = {
    scenarios: {
        double_submit: { executor: 'per-vu-iterations', vus: USERS, iterations: 1, maxDuration: '60s' },
    },
    batchPerHost: CLICKS,
    summaryTrendStats: ['min', 'med', 'p(95)', 'p(99)', 'max'],
    thresholds: {
        ...cleanRun,
        checks: ['rate==1'],
        checkout_created: [`count==${USERS}`],
        checkout_replayed: [`count==${USERS * (CLICKS - 1)}`],
        'http_req_duration{name:checkout}': ['p(95)<500', 'p(99)<1000'],
    },
};

export function setup() {
    return requireFreshStock(USERS);
}

export default function ({ itemId }) {
    const click = checkoutRequest(itemId, __VU, crypto.randomUUID());
    const responses = http.batch(Array(CLICKS).fill(click));

    responses.forEach(countOutcome);
    check(responses, {
        'all clicks return the same order': (all) =>
            new Set(all.map((response) => response.json('data.order_id'))).size === 1,
    });
}
