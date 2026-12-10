use std::io::{BufRead, SeekFrom};
use std::sync::Arc;
use std::time::{Duration, Instant};
use async_std::{
    io::{timeout, ReadExt, WriteExt, prelude::SeekExt}, 
    net::{Shutdown, TcpListener as AsyncTcpListener, TcpStream as AsyncTcpStream}, 
    task::{spawn, spawn_blocking}
};
use async_std::stream::StreamExt;
use crate::{http, io};
use async_lock::Semaphore;

const MAX_HEAD: usize = 8 * 1024;
const HEAD_TIMEOUT: Duration = Duration::from_secs(10);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_CONNECTIONS: usize = 512;
const MAX_REQUESTS_PER_CONN: usize = 100;
const WRITE_IDLE_TIMEOUT: Duration = Duration::from_secs(10);

enum Body {
    Bytes(Vec<u8>),
    File { file: std::fs::File, offset: u64, len: u64 },
}

enum RangeOutcome {
    Ignore,
    Satisfiable(u64, u64),
    Unsatisfiable,
}

pub struct Server {
    listener: AsyncTcpListener,
    address: String,
    port: String,
}

impl Server {
    pub async fn new(address: String, port: String) -> std::io::Result<Server> {
        Ok(Server {
            listener: AsyncTcpListener::bind(format!("{}:{}", address, port)).await.unwrap(),
            address,
            port,
        })
    }

    pub async fn run(self) {
        println!("listening on {}:{}", self.address, self.port);
        let limiter = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        let mut incoming = self.listener.incoming();
        loop {
            let permit = limiter.clone().acquire_arc().await;
            match incoming.next().await {
                Some(Ok(stream)) => {
                    spawn(async move {
                        handle_connection(stream).await;
                        drop(permit);
                    });
                }
                Some(Err(e)) => {
                    eprintln!("accept failed: {e}");
                    drop(permit);
                }
                None => break,
            }
        }
    }
}

async fn handle_connection(mut stream: AsyncTcpStream) {
    let mut pending: Vec<u8> = Vec::new();
    for _ in 0..MAX_REQUESTS_PER_CONN {
        let Some(head) = read_request_head(&mut stream, &mut pending).await else {
            break;
        };
        if !handle_request(&mut stream, &head).await {
            break;
        }
    }
    close_gracefully(&mut stream).await;
}

async fn handle_request(stream: &mut AsyncTcpStream, head: &[u8]) -> bool {
    let Some(Ok(line)) = head.lines().next() else {
        return false;
    };
    let mut parts = line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return false;
    };
    let version = parts.next().unwrap_or("");

    let connection = header_value(head, "connection")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let wants_keep_alive = if version == "HTTP/1.0" {
        connection.contains("keep-alive")
    } else {
        !connection.contains("close")
    };

    let has_body = header_value(head, "transfer-encoding").is_some()
        || header_value(head, "content-length")
        .map(|v| v.trim().parse::<u64>().map(|n| n > 0).unwrap_or(false))
        .unwrap_or(false);
    let keep_alive = wants_keep_alive && !has_body;

    if method != "GET" && method != "HEAD" {
        let body = Body::Bytes(b"405 Method Not Allowed".to_vec());
        let _ = send_response(
            stream,
            "405 Method Not Allowed",
            "text/plain; charset=utf-8",
            "Allow: GET, HEAD\r\n",
            body,
            method != "HEAD",
            false,
        ).await;
        return false;
    }
    let Some(url) = decode_path(target) else {
        return false;
    };

    let load_url = url.clone();
    let resource = spawn_blocking(move || io::load(&load_url)).await;
    let mut extra = String::new();

    let (status, ctype, body) = match resource {
        io::Resource::NotFound => (
            "404 Not Found",
            "text/plain; charset=utf-8",
            Body::Bytes(b"404 Not Found".to_vec()),
        ),
        io::Resource::File { file, len } => {
            let outcome = header_value(head, "range")
                .map(|v| parse_range(&v, len))
                .unwrap_or(RangeOutcome::Ignore);
            match outcome {
                RangeOutcome::Satisfiable(start, end) => {
                    extra = format!(
                        "Content-Range: bytes {}-{}/{}\r\nAccept-Ranges: bytes\r\n",
                        start, end, len
                    );
                    (
                        "206 Partial Content",
                        content_type(&url),
                        Body::File { file, offset: start, len: end - start + 1 },
                    )
                }
                RangeOutcome::Unsatisfiable => {
                    extra = format!("Content-Range: bytes */{}\r\n", len);
                    (
                        "416 Range Not Satisfiable",
                        "text/plain; charset=utf-8",
                        Body::Bytes(b"416 Range Not Satisfiable".to_vec()),
                    )
                }
                RangeOutcome::Ignore => {
                    extra = String::from("Accept-Ranges: bytes\r\n");
                    (
                        "200 OK",
                        content_type(&url),
                        Body::File { file, offset: 0, len },
                    )
                }
            }
        }
        io::Resource::Dir(entries) => (
            "200 OK",
            "text/html; charset=utf-8",
            Body::Bytes(http::content(&url, entries).into_bytes()),
        ),
    };
    let sent = send_response(stream, status, ctype, &extra, body, method == "GET", keep_alive).await;
    sent.is_ok() && keep_alive
}

async fn write_body(stream: &mut AsyncTcpStream, buf: &[u8]) -> std::io::Result<()> {
    for chunk in buf.chunks(64 * 1024) {
        timeout(WRITE_IDLE_TIMEOUT, stream.write_all(chunk)).await?;
    }
    Ok(())
}

async fn close_gracefully(stream: &mut AsyncTcpStream) {
    let _ = stream.flush().await;
    let _ = stream.shutdown(Shutdown::Write);
    let drain = async {
        let mut sink = [0u8; 1024];
        loop {
            match stream.read(&mut sink).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
        Ok::<(), std::io::Error>(())
    };

    let _ = timeout(CLOSE_TIMEOUT, drain).await;
}

fn take_head(pending: &mut Vec<u8>) -> Option<Vec<u8>> {
    let end = pending.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let head = pending[..end].to_vec();
    pending.drain(..end);
    Some(head)
}

async fn read_request_head(stream: &mut AsyncTcpStream, pending: &mut Vec<u8>) -> Option<Vec<u8>> {
    if let Some(head) = take_head(pending) {
        return Some(head);
    }
    let mut chunk = [0u8; 1024];
    let deadline = Instant::now() + HEAD_TIMEOUT;
    while pending.len() < MAX_HEAD {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        let Ok(n) = timeout(remaining, stream.read(&mut chunk)).await else {
            return None;
        };
        if n == 0 {
            return None;
        }
        pending.extend_from_slice(&chunk[..n]);
        if let Some(head) = take_head(pending) {
            return Some(head);
        }
    }
    None
}

fn decode_path(target: &str) -> Option<String> {
    let path = target.split('?').next().unwrap_or("");
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_val(bytes[i + 1])?;
            let lo = hex_val(bytes[i + 2])?;
            out.push(hi * 16 + lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn content_type(path: &str) -> &'static str {
    match std::path::Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
    {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "txt" | "md" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

async fn send_response(
    stream: &mut AsyncTcpStream,
    status: &str,
    ctype: &str,
    extra: &str,
    body: Body,
    send_body: bool,
    keep_alive: bool,
) -> std::io::Result<()> {
    let len = match &body {
        Body::Bytes(b) => b.len() as u64,
        Body::File { len, .. } => *len,
    };
    let connection = if keep_alive { "keep-alive" } else { "close" };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {len}\r\n{extra}Connection: {connection}\r\n\r\n"
    );
    write_body(stream, head.as_bytes()).await?;
    if !send_body {
        return Ok(());
    }
    match body {
        Body::Bytes(b) => write_body(stream, &b).await,
        Body::File { file, offset, len } => stream_file(stream, file, offset, len).await,
    }
}

async fn stream_file(
    stream: &mut AsyncTcpStream,
    file: std::fs::File,
    offset: u64,
    len: u64,
) -> std::io::Result<()> {
    let mut file = async_std::fs::File::from(file);
    if offset > 0 {
        file.seek(SeekFrom::Start(offset)).await?;
    }
    let mut buf = vec![0u8; 64 * 1024];
    let mut remaining = len;
    while remaining > 0 {
        let want = remaining.min(buf.len() as u64) as usize;
        let n = file.read(&mut buf[..want]).await?;
        if n == 0 {
            break;
        }
        write_body(stream, &buf[..n]).await?;
        remaining -= n as u64;
    }
    Ok(())
}

fn header_value(head: &[u8], name: &str) -> Option<String> {
    let text = std::str::from_utf8(head).ok()?;
    text.split("\r\n").skip(1).find_map(|line| {
        let (key, value) = line.split_once(':')?;
        if key.eq_ignore_ascii_case(name) {
            Some(value.trim().to_string())
        } else {
            None
        }
    })
}

fn parse_range(value: &str, total: u64) -> RangeOutcome {
    let Some(spec) = value.trim().strip_prefix("bytes=") else {
        return RangeOutcome::Ignore;
    };
    if spec.contains(',') {
        return RangeOutcome::Ignore;
    }
    let Some((start_s, end_s)) = spec.split_once('-') else {
        return RangeOutcome::Ignore;
    };
    let (start_s, end_s) = (start_s.trim(), end_s.trim());

    if start_s.is_empty() {
        let Ok(n) = end_s.parse::<u64>() else {
            return RangeOutcome::Ignore;
        };
        if n == 0 || total == 0 {
            return RangeOutcome::Unsatisfiable;
        }
        let n = n.min(total);
        return RangeOutcome::Satisfiable(total - n, total - 1);
    };

    let Ok(start) = start_s.parse::<u64>() else {
        return RangeOutcome::Ignore;
    };
    let end = if end_s.is_empty() {
        total.saturating_sub(1)
    } else {
        match end_s.parse::<u64>() {
            Ok(end) => end.min(total.saturating_sub(1)),
            Err(_) => return RangeOutcome::Ignore,
        }
    };
    if start > end || start >= total {
        return RangeOutcome::Unsatisfiable;
    }
    RangeOutcome::Satisfiable(start, end)
}
