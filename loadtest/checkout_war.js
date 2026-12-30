import http from 'k6/http';

import { checkoutRequest, cleanRun, countOutcome, requireFreshStock } from './lib.js';

// 409 SOLD_OUT is the expected answer for 1,900 of the 2,000 buyers...
http.setResponseCallback(http.expectedStatuses(200, 201, 409));

export const options = {
    scenarios: {
        war: { executor: 'per-vu-iterations', vus: 2000, iterations: 1, maxDuration: '60s' },
    },
    summaryTrendStats: ['min', 'med', 'p(95)', 'p(99)', 'max'],
    thresholds: {
        ...cleanRun,
        checkout_created: ['count==100'],
        checkout_sold_out: ['count==1900'],
        'http_req_duration{name:checkout}': ['p(95)<500', 'p(99)<1000'],
    },
};

export function setup() {
    return requireFreshStock(100);
}

export default function ({ itemId }) {
    const { url, body, params } = checkoutRequest(itemId, __VU, crypto.randomUUID());

    countOutcome(http.post(url, body, params));
}
