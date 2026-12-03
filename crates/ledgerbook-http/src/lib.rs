//! The HTTP adapter of ledgerbook (ADR 0007): one GET request, timed, made with `ureq`. It implements
//! the [`HttpClient`] port of `ledgerbook-runner`.

// Every public item is documented: a product that depends on ledgerbook reads this API in rustdoc.
#![warn(missing_docs)]

use std::io;
use std::time::{Duration, Instant};

use ledgerbook_runner::{HttpClient, HttpReply};

/// Requests URLs over the network, with the system's own TLS and proxy settings.
pub struct System;

impl HttpClient for System {
    fn get(&self, url: &str, limit: Duration) -> io::Result<HttpReply> {
        let start = Instant::now();
        // A status outside 2xx is a reply, not an error: the runner decides what it means.
        let response = ureq::get(url)
            .config()
            .timeout_global(Some(limit))
            .http_status_as_error(false)
            .build()
            .call()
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
        let reply = System.get(&url, Duration::from_secs(10)).expect("a reply");
        assert_eq!(reply.status, 200);
        assert!(reply.total >= reply.first_byte);
    }

    #[test]
    fn a_status_outside_2xx_is_a_reply_and_not_an_error() {
        let url = serve(FAILED, Duration::ZERO);
        let reply = System.get(&url, Duration::from_secs(10)).expect("a reply");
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
        assert!(System.get(&url, Duration::from_secs(10)).is_err());
    }

    #[test]
    fn a_response_slower_than_the_limit_is_an_error_at_the_limit() {
        let url = serve(OK, Duration::from_secs(3));
        let started = Instant::now();
        assert!(System.get(&url, Duration::from_millis(300)).is_err());
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the limit did not hold"
        );
    }
}
