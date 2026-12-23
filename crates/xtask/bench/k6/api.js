// An API: many clients, three reads for every write, writes carry a 2 KiB JSON body.
import http from 'k6/http';
import { check } from 'k6';
import { BASE, MAIN, address, options as base } from './lib/common.js';
export { handleSummary } from './lib/common.js';

export const options = base();
const body = JSON.stringify({ items: Array(64).fill('abcdefghijklmnopqrstuvwxyz') });

export default function () {
  const headers = { 'x-forwarded-for': address(__VU), 'content-type': 'application/json' };
  const params = { headers, tags: MAIN };
  const response =
    __ITER % 4 === 3 ? http.post(`${BASE}/v1/orders`, body, params) : http.get(`${BASE}/v1/orders/42`, params);
  check(response, { 'reached the backend': (r) => r.status === 200 }, MAIN);
}
