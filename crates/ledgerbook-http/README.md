# ledgerbook-http

The HTTP adapter of the runner's `HttpClient` port: one timed request, a GET, or a POST with its body's bytes and its `Content-Type`. It depends on [`ledgerbook-runner`](../ledgerbook-runner/README.md) only, and uses `ureq` ([ADR 23x5](../../docs/adr/2026-12-03-153149-23x5-observers.md), [ADR s8f8](../../docs/adr/2026-12-04-063737-s8f8-service-memory-requests-and-predictions.md), [ADR j2u3](../../docs/adr/2026-12-04-063737-j2u3-service-footprint-and-request-body-file.md)).

- **The time limit** covers the whole request. A request that is slower is an error at the limit.
- **A status outside 2xx is a reply,** not an error. The runner decides what it means.
- **`first_byte`** is the time from sending the request until `ureq` has read the response headers. **`total`** is the time until the whole body has been read.
- **Proxy settings** come from the environment.
- **TLS** is `rustls` with its `aws-lc-rs` provider and the root certificates of `webpki-roots`. The key exchange offers the post-quantum hybrid group X25519MLKEM768 first ([ADR 9fre](../../docs/adr/2026-12-06-215000-9fre-post-quantum-key-exchange.md)).

## Test

Tests serve fixed responses from a local socket on a thread: a 200 with a body, a 500, a refused connection, and a response slower than the limit. Others read the request as it arrived: a POST with its body (bytes that are not UTF-8 text) and content type, a POST without a body, and a GET. A local TLS server that accepts only X25519MLKEM768 checks that a request negotiates it in a full handshake, without a retry. No test uses the network.
