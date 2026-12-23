// One GET, over and over. With ADDRESSES set, every virtual user is a different client.
import http from 'k6/http';
import { check } from 'k6';
import { BASE, PATH, EXPECT, MAIN, address, options as base } from './lib/common.js';
export { handleSummary } from './lib/common.js';

export const options = base({ noConnectionReuse: __ENV.NEW_CONNECTIONS === 'true' });
http.setResponseCallback(http.expectedStatuses(...EXPECT));

export default function () {
  const headers = __ENV.ADDRESSES === 'true' ? { 'x-forwarded-for': address(__VU) } : {};
  const response = http.get(BASE + PATH, { headers, redirects: 0, tags: MAIN });
  check(response, { 'expected status': (r) => EXPECT.includes(r.status) }, MAIN);
}
