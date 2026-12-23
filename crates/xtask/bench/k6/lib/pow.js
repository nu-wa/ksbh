import http from 'k6/http';
import crypto from 'k6/crypto';
import { BASE, address } from './common.js';

// Solves the proof-of-work challenge `count` times, each as a different visitor, and returns the
// headers that make a request that visitor's.
export function solvedVisitors(count) {
  const visitors = [];
  for (let n = 0; n < count; n++) {
    http.cookieJar().clear(BASE);
    const headers = { 'x-forwarded-for': address(n) };
    const page = http.get(`${BASE}/`, { headers, responseType: 'text' });
    const found = /name="challenge"[^>]*value="([^"]+)"|value="(\d+\.\d+\.\d+\.[0-9a-f]+)"/.exec(page.body);
    if (page.status !== 401 || !found) {
      throw new Error(`expected a challenge page, got ${page.status}: ${String(page.body).slice(0, 300)}`);
    }
    const challenge = found[1] || found[2];
    const zeros = '0'.repeat(Number(challenge.split('.')[1]));
    let nonce = 0;
    while (!crypto.sha256(challenge + nonce, 'hex').startsWith(zeros)) nonce++;

    const cookies = http.cookieJar().cookiesForURL(BASE);
    const cookie = Object.keys(cookies).map((name) => `${name}=${cookies[name][0]}`).join('; ');
    const solved = http.get(`${BASE}/pow?challenge=${encodeURIComponent(challenge)}&nonce=${nonce}&redirect_to=/`, {
      headers,
      redirects: 0,
    });
    if (solved.status !== 302) throw new Error(`solution refused with ${solved.status}`);
    visitors.push({ 'x-forwarded-for': address(n), cookie });
  }
  http.cookieJar().clear(BASE);
  return visitors;
}
