// The pages KSBH renders itself. Each response must be the right status and a complete document.
import http from 'k6/http';
import { check } from 'k6';
import { MAIN, options as base } from './lib/common.js';
export { handleSummary } from './lib/common.js';

export const options = base({ discardResponseBodies: false });
http.setResponseCallback(http.expectedStatuses(401, 404, 502, 503));

const port = __ENV.BASE.split(':')[2];
const pages = [
  { host: 'challenge.test', status: [401], contains: 'name="nonce"' },
  { host: 'nobody.test', status: [404], contains: '404' },
  // 502 at first, then 503 once the health check has marked the backend down.
  { host: 'down.test', status: [502, 503], contains: '50' },
  { host: 'broken.test', status: [503], contains: '503' },
];

export default function () {
  const page = pages[__ITER % pages.length];
  const response = http.get(`https://${page.host}:${port}/`, { tags: MAIN });
  check(
    response,
    {
      'right page': (r) =>
        page.status.includes(r.status) && r.body && r.body.includes(page.contains) && r.body.includes('</html>'),
    },
    MAIN,
  );
}
