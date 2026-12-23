// Many requests of different shapes through modules that must let every one of them through. A
// single other answer means a module did not see its own configuration or request correctly.
import http from 'k6/http';
import { check } from 'k6';

export const options = {
  scenarios: {
    hammer: { executor: 'constant-vus', vus: 64, duration: '60s' },
  },
  thresholds: {
    checks: ['rate==1'],
  },
  discardResponseBodies: true,
};

export default function () {
  const n = __ITER % 23;
  const response = http.get(`http://127.0.0.1:${__ENV.KSBH_PORT}/page/${'p'.repeat(n * 7)}?v=${__VU}`, {
    headers: { Host: 'modules.test', [`X-Extra-${n}`]: 'v'.repeat(n * 31) },
  });
  if (response.status !== 200) {
    console.warn(`wrong answer: ${response.status}`);
  }
  check(response, { 'answered 200': (r) => r.status === 200 });
}
