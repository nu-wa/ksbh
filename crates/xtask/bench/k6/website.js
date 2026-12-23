// Visitors who already solved the proof of work, browsing a site behind rate-limit, scanner and
// proof-of-work.
import http from 'k6/http';
import { check } from 'k6';
import { BASE, MAIN, options as base } from './lib/common.js';
import { solvedVisitors } from './lib/pow.js';
export { handleSummary } from './lib/common.js';

export const options = base({ noCookiesReset: true });

export function setup() {
  return solvedVisitors(32);
}

const pages = ['/', '/about', '/blog/a-post', '/assets/app.css', '/assets/app.js', '/search?q=shoes'];

export default function (visitors) {
  const headers = visitors[__VU % visitors.length];
  const page = pages[__ITER % pages.length];
  const response = http.get(BASE + page, { headers, redirects: 0, tags: MAIN });
  if (response.status !== 200) {
    console.warn(`wrong answer: ${response.status} ${response.error} on ${page}, vu ${__VU}, iteration ${__ITER}, cookie sent ${headers.cookie}, retry-after ${response.headers['Retry-After']}`);
  }
  check(response, { 'reached the backend': (r) => r.status === 200 }, MAIN);
}
