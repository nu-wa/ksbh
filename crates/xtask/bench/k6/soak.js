import http from "k6/http";
import { check } from "k6";

export const options = {
  scenarios: {
    soak: {
      executor: "constant-arrival-rate",
      rate: 1500,
      timeUnit: "1s",
      duration: "30m",
      preAllocatedVUs: 100,
      maxVUs: 400,
    },
  },
  thresholds: { checks: ["rate==1"] },
  discardResponseBodies: false,
};

const hosts = ["plain.test", "modules.test"];

export default function () {
  const host = hosts[__ITER % 2];
  const path = `/page/${__VU}/${__ITER}`;
  const response = http.get(`http://127.0.0.1:${__ENV.KSBH_PORT}${path}`, {
    headers: { Host: host },
    // k6 keeps metrics per name, and the name defaults to the URL. Every URL here is unique, so
    // without this k6 uses memory for each request until the machine runs out.
    tags: { name: host },
  });
  const right = response.status === 200 && response.body === `backend user= path=${path}`;
  if (!right) {
    console.error(`wrong answer: status ${response.status} for ${host}${path}: ${response.body}`);
  }
  check(response, { "right answer": () => right });
}
