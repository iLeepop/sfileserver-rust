use std::fmt::Display;
use std::io::{self, SeekFrom};
use std::time::Duration;

use async_std::io::{prelude::SeekExt, timeout, ReadExt, WriteExt};
use async_std::net::TcpStream;

const WRITE_IDLE_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_CHUNK: usize = 64 * 1024;

pub mod header {
    pub const CONTENT_TYPE: &str = "Content-Type";
    pub const CONTENT_LENGTH: &str = "Content-Length";
    pub const CONTENT_RANGE: &str = "Content-Range";
    pub const ACCEPT_RANGES: &str = "Accept-Ranges";
    pub const ALLOW: &str = "Allow";
    pub const CONNECTION: &str = "Connection";
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatusCode(u16);

impl StatusCode {
    pub const OK: StatusCode = StatusCode(200);
    pub const PARTIAL_CONTENT: StatusCode = StatusCode(206);
    pub const NOT_FOUND: StatusCode = StatusCode(404);
    pub const METHOD_NOT_ALLOWED: StatusCode = StatusCode(405);
    pub const RANGE_NOT_SATISFIABLE: StatusCode = StatusCode(416);

    pub fn reason(self) -> &'static str {
        match self.0 {
            200 => "OK",
            206 => "Partial Content",
            404 => "Not Found",
            405 => "Method Not Allowed",
            416 => "Range Not Satisfiable",
            _ => "",
        }
    }
}

impl Display for StatusCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)?;
        let reason = self.reason();
        if !reason.is_empty() {
            write!(f, " {reason}")?;
        }
        Ok(())
    }
}

pub enum Body {
    Bytes(Vec<u8>),
    File {
        file: std::fs::File,
        offset: u64,
        len: u64,
    },
}

impl Body {
    pub fn text(text: impl Into<String>) -> Body {
        Body::Bytes(text.into().into_bytes())
    }

    pub fn file(file: std::fs::File, offset: u64, len: u64) -> Body {
        Body::File { file, offset, len }
    }

    pub fn content_length(&self) -> u64 {
        match self {
            Body::Bytes(bytes) => bytes.len() as u64,
            Body::File { len, .. } => *len,
        }
    }
}

#[derive(Default)]
struct Headers {
    items: Vec<(String, String)>,
}

impl Headers {
    fn insert(&mut self, name: &str, value: impl Into<String>) {
        let v = value.into();
        match self
            .items
            .iter_mut()
            .find(|(existing, _)| existing.eq_ignore_ascii_case(name))
        {
            Some((_, slot)) => *slot = v,
            None => self.items.push((name.to_string(), v)),
        }
    }

    fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.items
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
    }
}

pub struct Response {
    status: StatusCode,
    headers: Headers,
    body: Body,
}

impl Response {
    pub fn new(status: StatusCode) -> Response {
        Response {
            status,
            headers: Headers::default(),
            body: Body::Bytes(Vec::new()),
        }
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Response {
        self.headers.insert(name, value);
        self
    }

    pub fn body(mut self, body: Body) -> Response {
        self.body = body;
        self
    }

    pub fn plain(status: StatusCode, message: impl Into<String>) -> Response {
        Response::new(status)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(Body::text(message))
    }

    pub fn status(&self) -> StatusCode {
        self.status
    }

    pub fn content_length(&self) -> u64 {
        self.body.content_length()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct WriteOptions {
    pub keep_alive: bool,
    pub head_only: bool,
}

impl Response {
    fn head_and_body(mut self, opts: WriteOptions) -> (String, Body) {
        let len = self.body.content_length();
        self.headers.insert(header::CONTENT_LENGTH, len.to_string());
        self.headers.insert(
            header::CONNECTION,
            if opts.keep_alive {
                "keep-alive"
            } else {
                "close"
            },
        );

        let mut head = String::with_capacity(256);
        head.push_str("HTTP/1.1 ");
        head.push_str(&self.status.to_string());
        head.push_str("\r\n");
        for (name, value) in self.headers.iter() {
            head.push_str(name);
            head.push_str(": ");
            head.push_str(value);
            head.push_str("\r\n");
        }
        head.push_str("\r\n");
        (head, self.body)
    }

    pub async fn write_to(self, stream: &mut TcpStream, opts: WriteOptions) -> io::Result<()> {
        let (head, body) = self.head_and_body(opts);
        write_chunked(stream, head.as_bytes()).await?;
        if opts.head_only {
            return Ok(());
        }
        match body {
            Body::Bytes(bytes) => write_chunked(stream, &bytes).await,
            Body::File { file, offset, len } => stream_file(stream, file, offset, len).await,
        }
    }
}

async fn write_chunked(stream: &mut TcpStream, buf: &[u8]) -> io::Result<()> {
    for chunk in buf.chunks(WRITE_CHUNK) {
        timeout(WRITE_IDLE_TIMEOUT, stream.write_all(chunk)).await?;
    }
    Ok(())
}

async fn stream_file(
    stream: &mut TcpStream,
    file: std::fs::File,
    offset: u64,
    len: u64,
) -> io::Result<()> {
    let mut file = async_std::fs::File::from(file);
    if offset > 0 {
        file.seek(SeekFrom::Start(offset)).await?;
    }
    let mut buf = vec![0u8; WRITE_CHUNK];
    let mut remaining = len;
    while remaining > 0 {
        let want = remaining.min(buf.len() as u64) as usize;
        let n = file.read(&mut buf[..want]).await?;
        if n == 0 {
            break;
        }
        write_chunked(stream, &buf[..n]).await?;
        remaining -= n as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(keep_alive: bool, head_only: bool) -> WriteOptions {
        WriteOptions {
            keep_alive,
            head_only,
        }
    }

    #[test]
    fn head_contains_status_and_crlf_headers() {
        let response = Response::plain(StatusCode::NOT_FOUND, "404 Not Found");
        let (head, body) = response.head_and_body(opts(false, false));
        assert_eq!(
            head,
            "HTTP/1.1 404 Not Found\r\n\
             Content-Type: text/plain; charset=utf-8\r\n\
             Content-Length: 13\r\n\
             Connection: close\r\n\
             \r\n"
        );
        assert_eq!(body.content_length(), 13);
    }

    #[test]
    fn content_length_cannot_be_overridden() {
        let response = Response::new(StatusCode::OK)
            .header(header::CONTENT_LENGTH, "999")
            .header(header::CONTENT_TYPE, "text/plain")
            .body(Body::text("hi"));
        let (head, _) = response.head_and_body(opts(true, false));
        assert!(head.contains("Content-Length: 2\r\n"), "{head}");
        assert!(!head.contains("999"), "{head}");
        assert!(head.contains("Connection: keep-alive\r\n"), "{head}");
    }

    #[test]
    fn duplicate_header_names_are_merged() {
        let response = Response::new(StatusCode::OK)
            .header("X-Test", "a")
            .header("x-test", "b");
        let (head, _) = response.head_and_body(opts(false, false));
        assert_eq!(
            head.to_ascii_lowercase().matches("x-test").count(),
            1,
            "{head}"
        );
        assert!(head.contains("X-Test: b\r\n"), "{head}");
    }
}
