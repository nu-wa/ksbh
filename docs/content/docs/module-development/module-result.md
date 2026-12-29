+++
title = "Module Result"
weight = 30
path = "/docs/module-development/module-result/"
[extra]
icon = "file-text"
description = "What a module can return"
+++

# Module Results

`handle` returns `Result<Outcome, ModuleError>`. There are five things it can mean.

## Let the request through

```rust
Ok(continue_request())
```

## Let it through with header changes

```rust
Ok(continue_with(vec![set_header("x-checked-by", b"my-module")]))
```

The operations are `Set`, `Append` and `Remove`, applied in order. Changing `host`, `cookie`, `content-length` or a hop-by-hop header is an error.

## Answer the request

```rust
Ok(respond!(403))
Ok(respond!(200, text: "hello"))
Ok(redirect(302, "/login"))
Ok(respond_html(401, "<h1>Sign in</h1>"))
```

An error status (400 to 599) with no body, like `respond!(403)`, gets KSBH's built-in error page. Give the response a body to send your own instead.

For other headers, build a `Response` and return `Outcome::Respond(response)`. Answering ends the chain: later modules and the backend do not see the request.

## Fail

```rust
Err(ModuleError::Internal("database is on fire".into()))
```

An error, a trap or a timeout is handled by the failure policy. `fail-closed` refuses the request and `fail-open` lets it continue. The message is logged and is never sent to the client.

Do not return an error to block a client. Answer with the status you want.

## Edit a response

A module that lists `OnResponse` in `events` runs when a response is about to be sent. It runs for the backend's responses and for the responses KSBH writes itself: error pages, static files, redirects and answers from other modules. A request refused before it is parsed, as malformed or ambiguous, skips these modules, and one that matches no route runs only the global ones. It runs once per response, after the request events.

```rust
module_metadata! {
    mod_type: "security-headers",
    events: [OnResponse],
    capabilities: [Logging],
    reads: [],
}

// in `handle`
let response = request_call(&call).response.as_ref();   // status and headers of the response
Ok(edit_response(vec![set_header("x-frame-options", b"DENY")]))
```

`request_call(&call).request` is the request, with the parts you list in `reads`. `request_call(&call).response` is `Some` and holds the response's `status` and `headers`.

Only the headers can change, with the same `Set`, `Append` and `Remove` operations. Returning `continue_request()` leaves the response alone. Returning `respond` or changing a header that framing depends on (`content-length`, `transfer-encoding`, `connection` and the like) is an error that the failure policy handles. A module runs before KSBH adds the session cookie, so it cannot remove that. Interim `1xx` responses are skipped.
