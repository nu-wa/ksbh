// Signed-in users of an app behind the OIDC module. setup() signs in at Dex like a browser.
import http from 'k6/http';
import { check } from 'k6';
import { BASE, MAIN, options as base } from './lib/common.js';
export { handleSummary } from './lib/common.js';

export const options = base({ noCookiesReset: true });

export function setup() {
  const sessions = [];
  for (let n = 0; n < 8; n++) {
    http.cookieJar().clear(BASE);
    const form = http.get(`${BASE}/`, { responseType: 'text' });
    const done = form.submitForm({
      fields: { login: 'admin@example.com', password: 'password' },
      params: { responseType: 'text' },
    });
    if (done.status !== 200) throw new Error(`sign-in ended with ${done.status} at ${done.url}: ${done.body}`);
    const cookies = http.cookieJar().cookiesForURL(`${BASE}/`);
    sessions.push(Object.keys(cookies).map((name) => `${name}=${cookies[name][0]}`).join('; '));
  }
  http.cookieJar().clear(BASE);
  return sessions;
}

export default function (sessions) {
  const headers = { cookie: sessions[__VU % sessions.length] };
  const response = http.get(`${BASE}/dashboard`, { headers, redirects: 0, tags: MAIN });
  check(response, { 'reached the backend': (r) => r.status === 200 }, MAIN);
}
