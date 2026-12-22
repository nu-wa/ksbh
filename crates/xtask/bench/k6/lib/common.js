// Options and summary shared by every benchmark script. The harness passes everything by env.
export const BASE = __ENV.BASE;
export const PATH = __ENV.PATH_ || '/';
export const EXPECT = (__ENV.EXPECT || '200').split(',').map(Number);

const load =
  __ENV.MODE === 'max'
    ? { executor: 'constant-vus', vus: 64, duration: __ENV.DURATION }
    : {
        executor: 'constant-arrival-rate',
        rate: Number(__ENV.RATE),
        timeUnit: '1s',
        duration: __ENV.DURATION,
        preAllocatedVUs: 64,
        maxVUs: 512,
      };

export function options(extra) {
  return Object.assign(
    {
      scenarios: { main: load },
      insecureSkipTLSVerify: true,
      hosts: JSON.parse(__ENV.HOSTS || '{}'),
      discardResponseBodies: true,
      summaryTrendStats: ['p(50)', 'p(90)', 'p(99)', 'p(99.9)'],
      // Thresholds are what makes k6 report a tagged sub-metric. Requests made in setup() and by
      // bots carry another tag, so these numbers are only the traffic being measured.
      thresholds: {
        'http_req_duration{kind:main}': ['max>=0'],
        'http_reqs{kind:main}': ['count>=0'],
        'checks{kind:main}': ['rate>=0'],
      },
      setupTimeout: '120s',
    },
    extra || {},
  );
}

export const MAIN = { kind: 'main' };

export function address(n) {
  return `198.18.${Math.floor(n / 250) % 250}.${(n % 250) + 1}`;
}

export function handleSummary(data) {
  return { [__ENV.SUMMARY]: JSON.stringify(data.metrics) };
}
