// Hundreds of users at once, each with their own name. The backend answers with the name it
// received, so any response carrying another name was delivered to the wrong user.
import http from 'k6/http';
import { check } from 'k6';
import { Counter } from 'k6/metrics';

const wrongUser = new Counter('wrong_user');

export const options = {
  scenarios: {
    users: { executor: 'constant-vus', vus: 300, duration: '40s' },
  },
  thresholds: {
    wrong_user: ['count==0'],
    // A module can time out on a busy machine, so a stray failure is not what this looks for.
    checks: ['rate>0.9999'],
  },
};

export default function () {
  const user = `user-${__VU}-${__ITER}`;
  const host = __ITER % 2 ? 'plain.test' : 'modules.test';
  const response = http.get(`http://127.0.0.1:${__ENV.KSBH_PORT}/page/${user}`, {
    headers: { Host: host, 'X-User': user },
    // Without one name for all URLs, k6 keeps metrics for each of them and uses over 7 GB.
    tags: { name: 'page' },
  });
  const answered = check(response, { 'answered 200': (r) => r.status === 200 });
  if (answered && response.body !== `backend user=${user} path=/page/${user}`) {
    wrongUser.add(1);
    console.error(`sent ${user}, received: ${response.body}`);
  }
}
