+++
id = "9fre"
title = "Post-quantum key exchange for HTTP observers"
date = 2026-12-06
needs = ["23x5"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "The TLS request offers X25519MLKEM768 first, in a full handshake without a retry"
check = "test crates/ledgerbook-http/src/lib.rs::a_tls_request_offers_the_post_quantum_hybrid_key_exchange_first"
+++
# ADR 9fre: Post-quantum key exchange for HTTP observers

Approved by the owner's instruction of 2026-12-06 to implement post-quantum cryptography in every product, as the chrysopoet organisation's ADR 0002 decides.

## Context

The chrysopoet organisation's ADR 0002 decides that every TLS connection a product makes uses the post-quantum hybrid key exchange X25519MLKEM768, through `rustls` with its `aws-lc-rs` provider, and that a test checks the group a connection negotiates. Traffic recorded today could otherwise be decrypted by a future quantum computer.

ledgerbook makes TLS connections in one place: `ledgerbook-http`, the adapter of the runner's HTTP observers ([ADR 23x5](../2-design/23x5-observers.md)), which requests a spec's `https://` URL with `ureq`. `ureq` 3.5 builds its TLS on rustls's `ring` provider, which has no post-quantum key exchange, and `rustls` 0.23.48 deprecates that provider for this reason. `ureq` 3.6 builds it on the `aws-lc-rs` provider, whose default groups start with X25519MLKEM768 from `rustls` 0.23.48. ledgerbook signs nothing, and its SHA-256 (the digest of a spec's files) needs no change.

## Decision

- **`ledgerbook-http` requires `ureq` 3.6 or later,** so its TLS uses the `aws-lc-rs` provider. The lock file has `ureq` 3.6.0 and `rustls` 0.23.48.
- **A test pins the key exchange.** A local TLS server that accepts only X25519MLKEM768 sees a request from `System` negotiate it in a full handshake, without a retry, so the client offered it in its first message. A dependency change that drops the group fails the test. The test needs no network.
- **No setting.** The group is not configurable: the post-quantum exchange is the default, not a user setting, and a server that lacks it still agrees on X25519.
- **The test's server** comes from two dev-dependencies, `rustls` and `rcgen`, both on `aws-lc-rs`. They do not ship.

## Consequences

**Positive**
- An HTTP observer's TLS traffic is protected against harvest-now, decrypt-later.
- `ring` leaves the shipped build.

**Negative**
- The command ships 110 crates, against 106 before (`cargo tree -e normal,build`, recorded with ledgerbook as measurement `shipped-dependencies`).

**Negative**
- `aws-lc-sys` replaces `ring` in the build. Both are C, but `aws-lc-sys` needs `cmake` and a C compiler on each system that builds ledgerbook.
- The first message of a TLS handshake is about 1.2 KB larger. An observer's `first_byte` time can include it.

## Alternatives considered

- **Keep `ureq` 3.5 and set a hybrid group on a custom rustls configuration.** Rejected: the `ring` provider has no ML-KEM, so a group would need a second library.
- **Pass `rustls`'s `prefer-post-quantum` feature on `rustls` 0.23.47.** Rejected: `rustls` 0.23.48 makes the hybrid group first by default, and a feature flag is lost easily under `default-features = false`.
- **Check only the configuration (the provider's group list).** Rejected: it would not show what a connection negotiates, which is what a dependency change can break.
