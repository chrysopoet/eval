# ledgerbook-http

The HTTP adapter of the runner's `HttpClient` port: one timed GET request. It depends on [`ledgerbook-runner`](../ledgerbook-runner/README.md) only, and uses `ureq` ([ADR 0007](../../docs/adr/0007-observers.md)).

- **The time limit** covers the whole request. A request that is slower is an error at the limit.
- **A status outside 2xx is a reply,** not an error. The runner decides what it means.
- **`first_byte`** is the time from sending the request until `ureq` has read the response headers. **`total`** is the time until the whole body has been read.
- **TLS and proxy settings** are the system's.

## Test

Tests serve fixed responses from a local socket on a thread: a 200 with a body, a 500, a refused connection, and a response slower than the limit. No test uses the network.
