//! Loopback-only HTTP discovery and WebSocket transport. Both connections,
//! including reads from slow peers, share one absolute deadline.
use super::Browser;
use anyhow::{Context, Result, ensure};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::TcpStream,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
use tungstenite::{WebSocket, client::client_with_config, protocol::WebSocketConfig};

const HEADERS: usize = 16 * 1024;
const LIST: usize = 2 * 1024 * 1024;
const MESSAGE: usize = 16 * 1024 * 1024;

pub(super) struct Connection<'a> {
    socket: TcpStream,
    owner: &'a Browser<'a>,
    remaining: usize,
}
impl Read for Connection<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.remaining == 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let len = buf.len().min(self.remaining);
        loop {
            self.owner.check()?;
            match self.socket.read(&mut buf[..len]) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Ok(n) => {
                    self.remaining -= n;
                    return Ok(n);
                }
                Err(e) => return Err(e),
            }
        }
    }
}
impl Write for Connection<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.owner.check()?;
        self.socket.write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}

impl Browser<'_> {
    pub(super) fn check(&self) -> io::Result<()> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(io::Error::other("Browser request cancelled"));
        }
        if Instant::now() >= self.deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "Browser timed out"));
        }
        Ok(())
    }
    fn connect(&self, remaining: usize) -> Result<Connection<'_>> {
        self.check()?;
        let socket = TcpStream::connect_timeout(
            &self.address,
            self.deadline.saturating_duration_since(Instant::now()),
        )
        .context("Cannot connect to the debugger")?;
        socket.set_read_timeout(Some(Duration::from_millis(200)))?;
        socket.set_write_timeout(Some(Duration::from_millis(500)))?;
        Ok(Connection {
            socket,
            owner: self,
            remaining,
        })
    }
    pub(super) fn list(&self) -> Result<Vec<u8>> {
        let mut stream = self.connect(HEADERS + LIST + 1)?;
        write!(
            stream,
            "GET /json/list HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nAccept: application/json\r\n\r\n",
            self.address
        )?;
        read_list(BufReader::new(stream))
    }
    pub(super) fn socket(&self, id: &str) -> Result<WebSocket<Connection<'_>>> {
        let uri = format!("ws://{}/devtools/page/{id}", self.address);
        let config = WebSocketConfig::default()
            .max_frame_size(Some(MESSAGE))
            .max_message_size(Some(MESSAGE));
        // Unlike connect(), client_with_config handshakes on our existing TCP
        // connection. No proxy, DNS, redirect or alternate endpoint is involved.
        let (socket, _) = client_with_config(uri, self.connect(MESSAGE * 2)?, Some(config))
            .map_err(|_| anyhow::anyhow!("Browser refused the debugger connection"))?;
        Ok(socket)
    }
}

fn read_list(mut stream: impl BufRead) -> Result<Vec<u8>> {
    let mut headers = vec![];
    let mut limited = stream.by_ref().take(HEADERS as u64);
    while !headers.ends_with(b"\r\n\r\n") {
        ensure!(
            limited.read_until(b'\n', &mut headers)? != 0,
            "Invalid browser HTTP headers"
        );
    }
    let mut fields = [httparse::EMPTY_HEADER; 64];
    let mut response = httparse::Response::new(&mut fields);
    ensure!(
        response.parse(&headers).is_ok_and(|s| s.is_complete()) && response.code == Some(200),
        "Browser did not return the page list"
    );
    // Chromium sends Content-Length. Only accept that or a body delimited by
    // connection close, not compressed data or ambiguous transfer framing.
    let mut length = None;
    for header in response.headers {
        ensure!(
            !header.name.eq_ignore_ascii_case("transfer-encoding")
                && !header.name.eq_ignore_ascii_case("content-encoding"),
            "Unsupported browser HTTP encoding"
        );
        if header.name.eq_ignore_ascii_case("content-length") {
            ensure!(length.is_none(), "Ambiguous browser HTTP length");
            let size = std::str::from_utf8(header.value)
                .ok()
                .and_then(|s| s.parse::<usize>().ok())
                .context("Invalid browser HTTP length")?;
            ensure!(size <= LIST, "Browser page list too large");
            length = Some(size);
        }
    }
    let mut body = Vec::new();
    stream
        .take(length.unwrap_or(LIST + 1) as u64)
        .read_to_end(&mut body)?;
    ensure!(
        body.len() <= LIST && length.is_none_or(|n| n == body.len()),
        "Incomplete or oversized browser page list"
    );
    Ok(body)
}

#[cfg(test)]
#[test]
fn http_discovery_refuses_redirects_ambiguous_or_truncated_responses() {
    assert_eq!(
        read_list(&b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n[]"[..]).unwrap(),
        b"[]"
    );
    for head in [
        "302 Redirect\r\nLocation: https://example.invalid",
        "200 OK\r\nContent-Length: 200",
        "200 OK\r\nContent-Length: 2147483647",
        "200 OK\r\nContent-Length: 2\r\nContent-Length: 2",
        "200 OK\r\nTransfer-Encoding: chunked",
    ] {
        let input = format!("HTTP/1.1 {head}\r\n\r\n[]");
        assert!(read_list(input.as_bytes()).is_err());
    }
}
