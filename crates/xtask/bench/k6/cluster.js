// A public site and an internal app behind OIDC on one listener. setup() signs in at Dex for the
// app like a browser. 7 in 10 requests are anonymous visits to the site, 3 are signed-in users.
import http from 'k6/http';
import { check } from 'k6';
import { BASE, MAIN, options as base } from './lib/common.js';
export { handleSummary } from './lib/common.js';

export const options = base({ noCookiesReset: true });
const SITE = BASE.replace('sso.test', 'bench.test');
const pages = ['/', '/about', '/blog/a-post', '/assets/app.css', '/assets/app.js', '/search?q=shoes'];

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
  const toApp = __ITER % 10 >= 7;
  const url = toApp ? `${BASE}/dashboard` : SITE + pages[__ITER % pages.length];
  const headers = toApp ? { cookie: sessions[__VU % sessions.length] } : {};
  const response = http.get(url, { headers, redirects: 0, tags: MAIN });
  check(response, { 'reached the backend': (r) => r.status === 200 }, MAIN);
}
