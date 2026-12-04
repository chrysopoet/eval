//! The HTTP adapter of ledgerbook (ADR 0007, ADR 0015): one request, a GET or a POST with its body,
//! timed, made with `ureq`. It implements the [`HttpClient`] port of `ledgerbook-runner`.

// Every public item is documented: a product that depends on ledgerbook reads this API in rustdoc.
#![warn(missing_docs)]

use std::io;
use std::time::{Duration, Instant};

use ledgerbook_runner::{HttpClient, HttpReply, Method, Request};

/// Requests URLs over the network, with the system's own TLS and proxy settings.
pub struct System;

impl HttpClient for System {
    fn send(&self, request: &Request, limit: Duration) -> io::Result<HttpReply> {
        let start = Instant::now();
        // A status outside 2xx is a reply, not an error: the runner decides what it means.
        let response = match request.method {
            Method::Get => ureq::get(&request.url)
                .config()
                .timeout_global(Some(limit))
                .http_status_as_error(false)
                .build()
                .call(),
            Method::Post => {
                let post = ureq::post(&request.url)
                    .config()
                    .timeout_global(Some(limit))
                    .http_status_as_error(false)
                    .build();
                match &request.body {
                    Some(body) => post
                        .header("Content-Type", &body.content_type)
                        .send(body.bytes.as_slice()),
                    None => post.send_empty(),
                }
            }
        }
        .map_err(to_io)?;
        let first_byte = start.elapsed();
        let status = response.status().as_u16();
        response.into_body().read_to_vec().map_err(to_io)?;
        Ok(HttpReply {
            status,
            first_byte,
            total: start.elapsed(),
        })
    }
}

fn to_io(error: ureq::Error) -> io::Error {
    io::Error::other(error.to_string())
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    use std::sync::mpsc;

    use ledgerbook_runner::Body;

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
    fn a_refused_connection_is_an_error() {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let url = format!("http://127.0.0.1:{port}/ready");
        assert!(System
            .send(&Request::get(&url), Duration::from_secs(10))
            .is_err());
    }

    #[test]
    fn a_response_slower_than_the_limit_is_an_error_at_the_limit() {
        let url = serve(OK, Duration::from_secs(3));
        let started = Instant::now();
        assert!(System
            .send(&Request::get(&url), Duration::from_millis(300))
            .is_err());
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the limit did not hold"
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
}
