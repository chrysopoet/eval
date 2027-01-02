//! The HTTP adapter of poet-eval (ADR 23x5): one request, a GET or a POST with its body,
//! timed, made with `ureq`. It implements the [`HttpClient`] port of `poet-eval-runner`.

// Every public item is documented: a product that depends on poet-eval reads this API in rustdoc.
#![warn(missing_docs)]

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use poet_eval_runner::{HttpClient, HttpReply, Method, Request};

/// How often an interruptible HTTP request checks its cancellation predicate while waiting.
const INTERRUPT_POLL: Duration = Duration::from_millis(25);

/// A reusable HTTP client holding separate `ureq::Agent` instances for timed measurement requests
/// and service readiness probes.
///
/// Both agents disable automatic redirect following (`max_redirects(0)` with
/// `max_redirects_will_error(false)`) and return non-2xx responses as [`HttpReply`] values so
/// callers observe exact HTTP status codes and single-hop timings. Readiness probes disable idle
/// connection pooling so probes never hold open sockets across service restarts or warm the timed
/// request pool; timed requests keep a small bounded idle pool for steady-state measurements.
/// TLS offers the post-quantum hybrid key exchange X25519MLKEM768 first (ADR 23x5).
pub struct Client {
    timed: ureq::Agent,
    probe: ureq::Agent,
}

impl Client {
    /// Builds a new reusable HTTP client with isolated timed and probe agents.
    pub fn new() -> Self {
        let timed = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .max_idle_connections(8)
            .max_idle_connections_per_host(4)
            .build()
            .new_agent();
        let probe = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .max_idle_connections(0)
            .max_idle_connections_per_host(0)
            .build()
            .new_agent();
        Self { timed, probe }
    }
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

/// Process-wide reusable HTTP client with the environment's proxy settings. TLS offers the
/// post-quantum hybrid key exchange X25519MLKEM768 first (ADR 23x5).
pub struct System;

fn shared_client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(Client::new)
}

impl HttpClient for Client {
    fn send(&self, request: &Request, limit: Duration) -> io::Result<HttpReply> {
        execute_request(&self.timed, request, limit, None)
    }

    fn probe(&self, request: &Request, limit: Duration) -> io::Result<HttpReply> {
        execute_request(&self.probe, request, limit, None)
    }

    fn send_streaming(
        &self,
        request: &Request,
        limit: Duration,
        on_chunk: &mut dyn FnMut(&[u8], Duration) -> io::Result<()>,
    ) -> io::Result<HttpReply> {
        execute_request_streaming(&self.timed, request, limit, None, on_chunk)
    }

    fn send_interruptible(
        &self,
        request: &Request,
        limit: Duration,
        interrupted: &dyn Fn() -> bool,
    ) -> io::Result<HttpReply> {
        if interrupted() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "interrupted"));
        }
        let agent = self.timed.clone();
        let owned = request.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("poet-eval-http".into())
            .spawn(move || {
                let result = execute_request(&agent, &owned, limit, Some(&worker_cancel));
                let _ = tx.send(result);
            })?;

        loop {
            match rx.recv_timeout(INTERRUPT_POLL) {
                Ok(result) => return result,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if interrupted() {
                        cancel.store(true, Ordering::SeqCst);
                        return Err(io::Error::new(io::ErrorKind::Interrupted, "interrupted"));
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::other("HTTP worker terminated unexpectedly"));
                }
            }
        }
    }
}

impl HttpClient for System {
    fn send(&self, request: &Request, limit: Duration) -> io::Result<HttpReply> {
        shared_client().send(request, limit)
    }

    fn probe(&self, request: &Request, limit: Duration) -> io::Result<HttpReply> {
        shared_client().probe(request, limit)
    }

    fn send_interruptible(
        &self,
        request: &Request,
        limit: Duration,
        interrupted: &dyn Fn() -> bool,
    ) -> io::Result<HttpReply> {
        shared_client().send_interruptible(request, limit, interrupted)
    }

    fn send_streaming(
        &self,
        request: &Request,
        limit: Duration,
        on_chunk: &mut dyn FnMut(&[u8], Duration) -> io::Result<()>,
    ) -> io::Result<HttpReply> {
        shared_client().send_streaming(request, limit, on_chunk)
    }
}

/// Wraps a reader so streaming body drains stop promptly if `cancel` is set.
struct CancelReader<'a, R> {
    inner: R,
    cancel: Option<&'a AtomicBool>,
}

impl<R: io::Read> io::Read for CancelReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(flag) = self.cancel {
            if flag.load(Ordering::Relaxed) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "interrupted"));
            }
        }
        self.inner.read(buf)
    }
}

fn execute_request(
    agent: &ureq::Agent,
    request: &Request,
    limit: Duration,
    cancel: Option<&AtomicBool>,
) -> io::Result<HttpReply> {
    let mut sink = |_bytes: &[u8], _elapsed: Duration| Ok(());
    execute_request_streaming(agent, request, limit, cancel, &mut sink)
}

fn execute_request_streaming(
    agent: &ureq::Agent,
    request: &Request,
    limit: Duration,
    cancel: Option<&AtomicBool>,
    on_chunk: &mut dyn FnMut(&[u8], Duration) -> io::Result<()>,
) -> io::Result<HttpReply> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "interrupted"));
    }
    // Prepare the request builder before starting the timer so setup cost stays outside measurements.
    let (start, response) = match request.method {
        Method::Get => {
            let call = agent
                .get(&request.url)
                .config()
                .timeout_global(Some(limit))
                .build();
            let start = Instant::now();
            let response = call.call().map_err(to_io)?;
            (start, response)
        }
        Method::Post => {
            let post = agent
                .post(&request.url)
                .config()
                .timeout_global(Some(limit))
                .build();
            match &request.body {
                Some(body) => {
                    let post = post.header("Content-Type", &body.content_type);
                    let start = Instant::now();
                    let response = post.send(body.bytes.as_slice()).map_err(to_io)?;
                    (start, response)
                }
                None => {
                    let start = Instant::now();
                    let response = post.send_empty().map_err(to_io)?;
                    (start, response)
                }
            }
        }
    };
    let first_byte = start.elapsed();
    let status = response.status().as_u16();
    // Stream the response body in fixed 8 KiB chunks with per-chunk arrival times and no 10 MiB cap.
    let mut reader = CancelReader {
        inner: response.into_body().into_reader(),
        cancel,
    };
    let mut buf = [0u8; 8192];
    loop {
        match io::Read::read(&mut reader, &mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let at = start.elapsed();
                on_chunk(&buf[..n], at)?;
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {
                if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                    return Err(err);
                }
            }
            Err(err) => return Err(err),
        }
    }
    Ok(HttpReply {
        status,
        first_byte,
        total: start.elapsed(),
    })
}

fn to_io(error: ureq::Error) -> io::Error {
    match error {
        ureq::Error::Io(err) => err,
        ureq::Error::Timeout(_) => io::Error::new(io::ErrorKind::TimedOut, error.to_string()),
        ureq::Error::ConnectionFailed => {
            io::Error::new(io::ErrorKind::ConnectionRefused, error.to_string())
        }
        ureq::Error::BadUri(_) | ureq::Error::InvalidProxyUrl | ureq::Error::Http(_) => {
            io::Error::new(io::ErrorKind::InvalidInput, error.to_string())
        }
        ureq::Error::Protocol(_) | ureq::Error::LargeResponseHeader(_, _) => {
            io::Error::new(io::ErrorKind::InvalidData, error.to_string())
        }
        other => io::Error::other(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
    use std::sync::mpsc;
    use std::thread;

    use poet_eval_runner::Body;

    use super::*;

    /// Serves one response after `delay`, on a local port, and returns the URL to request.
    fn serve(response: &'static [u8], delay: Duration) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a local port");
        let url = format!("http://{}/ready", listener.local_addr().unwrap());
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut request = [0u8; 4096];
                let _ = stream.read(&mut request);
                thread::sleep(delay);
                let _ = stream.write_all(response);
            }
        });
        url
    }

    const OK: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nready";
    const FAILED: &[u8] =
        b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 4\r\nConnection: close\r\n\r\nno!!";

    #[test]
    fn a_reply_has_its_status_and_both_times() {
        let url = serve(OK, Duration::ZERO);
        let reply = System
            .send(&Request::get(&url), Duration::from_secs(10))
            .expect("a reply");
        assert_eq!(reply.status, 200);
        assert!(reply.total >= reply.first_byte);
    }

    #[test]
    fn a_status_outside_2xx_is_a_reply_and_not_an_error() {
        let url = serve(FAILED, Duration::ZERO);
        let reply = System
            .send(&Request::get(&url), Duration::from_secs(10))
            .expect("a reply");
        assert_eq!(reply.status, 500);
    }

    #[test]
    fn a_refused_connection_preserves_error_kind() {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let url = format!("http://127.0.0.1:{port}/ready");
        let err = System
            .send(&Request::get(&url), Duration::from_secs(10))
            .expect_err("connection refused");
        assert_eq!(err.kind(), io::ErrorKind::ConnectionRefused, "{err}");
    }

    #[test]
    fn a_response_slower_than_the_limit_preserves_timed_out_kind() {
        let url = serve(OK, Duration::from_secs(3));
        let started = Instant::now();
        let err = System
            .send(&Request::get(&url), Duration::from_millis(300))
            .expect_err("timed out");
        assert_eq!(err.kind(), io::ErrorKind::TimedOut, "{err}");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the limit did not hold"
        );
    }

    #[test]
    fn a_response_body_larger_than_ten_mib_drains_without_error() {
        // 16 MiB exceeds ureq's default 10 MiB read_to_vec cap and verifies constant-memory drain.
        let total_bytes: usize = 16 * 1024 * 1024;
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a local port");
        let url = format!("http://{}/large", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut req = [0u8; 4096];
            let _ = stream.read(&mut req);
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {total_bytes}\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(header.as_bytes());
            let chunk = vec![b'a'; 64 * 1024];
            let mut remaining = total_bytes;
            while remaining > 0 {
                let to_write = remaining.min(chunk.len());
                if stream.write_all(&chunk[..to_write]).is_err() {
                    break;
                }
                remaining -= to_write;
            }
        });

        let client = Client::new();
        let reply = client
            .send(&Request::get(&url), Duration::from_secs(10))
            .expect("16 MiB response drains cleanly");
        assert_eq!(reply.status, 200);
        assert!(reply.total >= reply.first_byte);
        handle.join().expect("server thread finished");
    }

    #[test]
    fn redirects_are_returned_explicitly_without_following() {
        let target_hits = Arc::new(AtomicUsize::new(0));
        let target_hits_clone = Arc::clone(&target_hits);
        let target_listener = TcpListener::bind("127.0.0.1:0").expect("bind target");
        let target_url = format!("http://{}/final", target_listener.local_addr().unwrap());
        thread::spawn(move || {
            if let Ok((mut stream, _)) = target_listener.accept() {
                target_hits_clone.fetch_add(1, AtomicOrdering::SeqCst);
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(OK);
            }
        });

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind redirector");
        let url = format!("http://{}/start", listener.local_addr().unwrap());
        let location = target_url.clone();
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let response = format!(
                    "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });

        let client = Client::new();
        let reply = client
            .send(&Request::get(&url), Duration::from_secs(10))
            .expect("302 returned as reply");
        assert_eq!(reply.status, 302);
        assert_eq!(
            target_hits.load(AtomicOrdering::SeqCst),
            0,
            "redirect target must not be contacted"
        );
    }

    #[test]
    fn probe_does_not_pool_while_timed_agent_is_reusable() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind keep-alive server");
        let url = format!("http://{}/ping", listener.local_addr().unwrap());
        let accepts = Arc::new(AtomicUsize::new(0));
        let accepts_clone = Arc::clone(&accepts);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop);
        let _ = listener.set_nonblocking(true);

        thread::spawn(move || {
            while !stop_clone.load(AtomicOrdering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        accepts_clone.fetch_add(1, AtomicOrdering::SeqCst);
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                        let mut buf = [0u8; 4096];
                        while let Ok(n) = stream.read(&mut buf) {
                            if n == 0 {
                                break;
                            }
                            let resp =
                                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\nok";
                            if stream.write_all(resp).is_err() {
                                break;
                            }
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let client = Client::new();
        // Two probes must open two distinct connections (zero idle pooling on probes).
        assert_eq!(
            client
                .probe(&Request::get(&url), Duration::from_secs(5))
                .expect("probe 1")
                .status,
            200
        );
        assert_eq!(
            client
                .probe(&Request::get(&url), Duration::from_secs(5))
                .expect("probe 2")
                .status,
            200
        );
        assert_eq!(accepts.load(AtomicOrdering::SeqCst), 2);

        // Two timed requests against a keep-alive server reuse the timed agent's pool (1 new accept).
        assert_eq!(
            client
                .send(&Request::get(&url), Duration::from_secs(5))
                .expect("timed 1")
                .status,
            200
        );
        assert_eq!(
            client
                .send(&Request::get(&url), Duration::from_secs(5))
                .expect("timed 2")
                .status,
            200
        );
        assert_eq!(accepts.load(AtomicOrdering::SeqCst), 3);
        stop.store(true, AtomicOrdering::SeqCst);
    }

    #[test]
    fn interruptible_request_cancels_promptly_while_waiting_for_headers() {
        let url = serve(OK, Duration::from_secs(10));
        let interrupted = Arc::new(AtomicBool::new(false));
        let trigger = Arc::clone(&interrupted);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(80));
            trigger.store(true, AtomicOrdering::SeqCst);
        });

        let started = Instant::now();
        let err = Client::new()
            .send_interruptible(&Request::get(&url), Duration::from_secs(10), &|| {
                interrupted.load(AtomicOrdering::SeqCst)
            })
            .expect_err("interrupted");
        assert_eq!(err.kind(), io::ErrorKind::Interrupted, "{err}");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "cancellation waited too long: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn interruptible_request_cancels_promptly_while_draining_slow_body() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind slow body server");
        let url = format!("http://{}/trickle", listener.local_addr().unwrap());
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req = [0u8; 4096];
                let _ = stream.read(&mut req);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 1048576\r\nConnection: close\r\n\r\n",
                );
                let chunk = [b'z'; 1024];
                for _ in 0..1024 {
                    if stream.write_all(&chunk).is_err() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(20));
                }
            }
        });

        let interrupted = Arc::new(AtomicBool::new(false));
        let trigger = Arc::clone(&interrupted);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(80));
            trigger.store(true, AtomicOrdering::SeqCst);
        });

        let started = Instant::now();
        let err = Client::new()
            .send_interruptible(&Request::get(&url), Duration::from_secs(10), &|| {
                interrupted.load(AtomicOrdering::SeqCst)
            })
            .expect_err("interrupted during body drain");
        assert_eq!(err.kind(), io::ErrorKind::Interrupted, "{err}");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "body drain cancellation waited too long: {:?}",
            started.elapsed()
        );
    }

    /// Serves one 200 on a local port and sends back the whole request it read: its head, and as
    /// many bytes of body as its Content-Length says.
    fn capture() -> (String, mpsc::Receiver<(String, Vec<u8>)>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a local port");
        let url = format!("http://{}/v1/completions", listener.local_addr().unwrap());
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut read = Vec::new();
            let mut chunk = [0u8; 4096];
            let (head, length) = loop {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    return;
                }
                read.extend_from_slice(&chunk[..n]);
                if let Some(end) = read.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&read[..end]).into_owned();
                    let length = head
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())?
                        })
                        .unwrap_or(0);
                    read.drain(..end + 4);
                    break (head, length);
                }
            };
            while read.len() < length {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                read.extend_from_slice(&chunk[..n]);
            }
            let _ = stream.write_all(OK);
            let _ = sender.send((head, read));
        });
        (url, receiver)
    }

    #[test]
    fn a_post_arrives_with_its_body_and_its_content_type_as_sent() {
        let (url, received) = capture();
        // Bytes, as a body file gives them, need not be UTF-8 text.
        let body = b"{\"prompt\": \"hello\xff\", \"max_tokens\": 1}";
        let request = Request {
            method: Method::Post,
            url,
            body: Some(Body {
                content_type: "application/json".into(),
                bytes: body.to_vec(),
            }),
        };
        let reply = System
            .send(&request, Duration::from_secs(10))
            .expect("a reply");
        assert_eq!(reply.status, 200);
        let (head, sent) = received
            .recv_timeout(Duration::from_secs(10))
            .expect("the request arrived");
        assert!(head.starts_with("POST /v1/completions "), "{head}");
        assert!(
            head.lines()
                .any(|line| line.eq_ignore_ascii_case("content-type: application/json")),
            "{head}"
        );
        assert_eq!(sent, body);
    }

    #[test]
    fn a_post_without_a_body_arrives_empty() {
        let (url, received) = capture();
        let request = Request {
            method: Method::Post,
            url,
            body: None,
        };
        System
            .send(&request, Duration::from_secs(10))
            .expect("a reply");
        let (head, sent) = received
            .recv_timeout(Duration::from_secs(10))
            .expect("the request arrived");
        assert!(head.starts_with("POST "), "{head}");
        assert!(sent.is_empty());
    }

    #[test]
    fn a_get_arrives_as_a_get() {
        let (url, received) = capture();
        System
            .send(&Request::get(&url), Duration::from_secs(10))
            .expect("a reply");
        let (head, _) = received
            .recv_timeout(Duration::from_secs(10))
            .expect("the request arrived");
        assert!(head.starts_with("GET /v1/completions "), "{head}");
    }

    /// What a TLS server saw of the client's handshake: the key exchange group it negotiated, and
    /// whether the client offered a key share for it at once or only after a retry.
    struct Handshake {
        group: Option<rustls::NamedGroup>,
        kind: Option<rustls::HandshakeKind>,
    }

    /// Serves TLS on a local port, accepting only the post-quantum hybrid group X25519MLKEM768, and
    /// returns the URL and what the server saw. Its certificate is self-signed, so the client
    /// refuses it after the key exchange: the group is settled by then.
    fn serve_tls_hybrid_only() -> (String, mpsc::Receiver<Handshake>) {
        use rustls::crypto::aws_lc_rs::{default_provider, kx_group};
        use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};

        let certified = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()])
            .expect("a test certificate");
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
            certified.signing_key.serialize_der(),
        ));
        let mut provider = default_provider();
        provider.kx_groups = vec![kx_group::X25519MLKEM768];
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .expect("TLS 1.3")
            .with_no_client_auth()
            .with_single_cert(vec![certified.cert.der().clone()], key)
            .expect("a server configuration");
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a local port");
        let url = format!("https://{}/ready", listener.local_addr().unwrap());
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut connection =
                    rustls::ServerConnection::new(Arc::new(config)).expect("a connection");
                // The client ends the handshake when it refuses the certificate.
                while connection.is_handshaking() {
                    if connection.complete_io(&mut stream).is_err() {
                        break;
                    }
                }
                let _ = sender.send(Handshake {
                    group: connection
                        .negotiated_key_exchange_group()
                        .map(|group| group.name()),
                    kind: connection.handshake_kind(),
                });
            }
        });
        (url, receiver)
    }

    #[test]
    fn a_tls_request_offers_the_post_quantum_hybrid_key_exchange_first() {
        let (url, seen) = serve_tls_hybrid_only();
        // The certificate is not trusted, so the request fails; the key exchange came before.
        let _ = System.send(&Request::get(&url), Duration::from_secs(10));
        let handshake = seen
            .recv_timeout(Duration::from_secs(10))
            .expect("the server saw a handshake");
        assert_eq!(handshake.group, Some(rustls::NamedGroup::X25519MLKEM768));
        // A full handshake without a retry: the client's first message had a key share for it.
        assert_eq!(handshake.kind, Some(rustls::HandshakeKind::Full));
    }
}
