// Real visitors browse at the fixed rate while bots probe for secrets as fast as they can. Only
// the visitors are measured: the question is what an attack does to them.
import http from 'k6/http';
import { check } from 'k6';
import { BASE, MAIN, address, options as base } from './lib/common.js';
import { solvedVisitors } from './lib/pow.js';
export { handleSummary } from './lib/common.js';

export const options = base({ noCookiesReset: true });
options.scenarios.bots = {
  executor: 'constant-vus',
  exec: 'bot',
  vus: 32,
  duration: __ENV.DURATION,
};

export function setup() {
  return solvedVisitors(32);
}

export default function (visitors) {
  const response = http.get(`${BASE}/`, { headers: visitors[__VU % visitors.length], redirects: 0, tags: MAIN });
  check(response, { 'visitor reached the backend': (r) => r.status === 200 }, MAIN);
}

const probes = ['/.env', '/.git/config', '/wp-login.php', '/phpmyadmin/', '/admin.php', '/backup.sql'];

export function bot() {
  http.get(BASE + probes[__ITER % probes.length], {
    headers: { 'x-forwarded-for': address(10000 + (__VU % 16)) },
    redirects: 0,
    tags: { kind: 'bot' },
  });
}
