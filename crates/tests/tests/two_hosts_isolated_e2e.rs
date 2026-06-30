//! S2 — Two hosts isolated.
//!
//! Stack: `tests/kind/stacks/two-hosts/`. Harness: `tests::stack::TestStack`.
//!
//! The stack defines two hosts (`app.s2.test.local`, `admin.s2.test.local`),
//! both routed to the shared `e2e-httpbin` backend, each with its own
//! ingress-scoped module chain (`s2-app-pow` on the app host,
//! `s2-admin-http-to-https` on the admin host). There is no global module.
//!
//! Each test creates its own `TestStack` (the harness's `kubectl apply` is
//! idempotent) and tears it down on success. A panic in a test body skips
//! teardown; the next test run's apply is also idempotent, and the
//! `test=s2` label sweep in CI cleans up the rest.
//!
//! S2's contracts are about host isolation, not cert-per-SNI. The TLS /
//! SNI per-host story is a follow-up.

use tests::stack::TestStack;

const S2_APP_BASE_HOST: &str = "app.two-hosts.test.local";
const S2_ADMIN_BASE_HOST: &str = "admin.two-hosts.test.local";

#[tokio::test]
#[ignore = "requires local kind e2e environment with S2 stack (mise run e2e)"]
async fn app_host_routes_to_backend() {
    let stack = TestStack::for_stack("two-hosts").await;
    let result: ::std::result::Result<(), String> = async {
        // The app host is wired with `s2-app-pow` (requiresBody: true). An
        // unknown client without a valid PoW cookie is challenged with a
        // 401 page that mentions the challenge. The contract under test
        // is that the app host is registered and answers on its own path.
        let app_host = stack.host_for(S2_APP_BASE_HOST);
        let body = stack
            .wait_for_route_with_body(&app_host, "/get", 401, "pow")
            .await;
        assert!(
            body.contains("pow") || body.contains("challenge") || body.contains("powForm"),
            "expected app host to surface a PoW challenge page, got `{}`",
            body
        );
        Ok(())
    }
    .await;
    stack.teardown().await;
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires local kind e2e environment with S2 stack (mise run e2e)"]
async fn admin_host_does_not_inherit_app_modules() {
    let stack = TestStack::for_stack("two-hosts").await;
    let result: ::std::result::Result<(), String> = async {
        // The admin host carries `s2-admin-http-to-https`, not POW. The
        // module redirects HTTP to HTTPS with a 3xx and a Location header
        // pointing at the admin host. We poll via `wait_for_route`, which
        // returns the live `reqwest::Response` on success — that lets us
        // inspect the Location header after the assertion on the status.
        let admin_host = stack.host_for(S2_ADMIN_BASE_HOST);
        let response = stack
            .wait_for_route(&admin_host, "/get", 301)
            .await;

        let status = response.status().as_u16();
        assert!(
            status == 301 || status == 308,
            "expected admin host to redirect HTTP->HTTPS with 301/308, got {}",
            status
        );

        let body = response
            .text()
            .await
            .expect("failed to read admin host redirect body");
        assert!(
            !(body.contains("pow") || body.contains("challenge") || body.contains("powForm")),
            "admin host must not leak PoW challenge markers from s2-app-pow, got `{}`",
            body
        );

        Ok(())
    }
    .await;
    stack.teardown().await;
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires local kind e2e environment with S2 stack (mise run e2e)"]
async fn subdomain_confusion_does_not_route() {
    let stack = TestStack::for_stack("two-hosts").await;
    let result: ::std::result::Result<(), String> = async {
        // An extra label appended to a registered host must NOT match
        // ksbh's host table. A suffix-or-substring match would route
        // `app.s2.test.local.evil.test` to the app ingress; an exact
        // match returns 404.
        let confused_host = format!("{}.evil.test", stack.host_for(S2_APP_BASE_HOST));
        stack.wait_for_route(&confused_host, "/get", 404).await;
        Ok(())
    }
    .await;
    stack.teardown().await;
    result.unwrap();
}
