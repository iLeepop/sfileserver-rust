use async_lock::Semaphore;
use async_std::stream::StreamExt;
use async_std::{
    io::{timeout, ReadExt, WriteExt},
    net::{Shutdown, TcpListener as AsyncTcpListener, TcpStream as AsyncTcpStream},
    task::{spawn, spawn_blocking},
};
use std::io::BufRead;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{
    dom::Ui,
    response::{header, Body, Response, StatusCode, WriteOptions},
};
use crate::{http, io};

const MAX_HEAD: usize = 8 * 1024;
const HEAD_TIMEOUT: Duration = Duration::from_secs(10);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_CONNECTIONS: usize = 512;
const MAX_REQUESTS_PER_CONN: usize = 100;

enum RangeOutcome {
    Ignore,
    Satisfiable(u64, u64),
    Unsatisfiable,
}

pub struct Server {
    listener: AsyncTcpListener,
    address: String,
    port: u16,
    verbose: bool,
    ui: Ui,
}

impl Server {
    pub async fn new(address: String, port: u16, verbose: bool, ui: Ui) -> std::io::Result<Server> {
        let listener = AsyncTcpListener::bind(format!("{}:{}", address, port)).await?;
        Ok(Server {
            listener,
            address,
            port,
            verbose,
            ui,
        })
    }

    pub async fn run(self) {
        println!("listening on {}:{}", self.address, self.port);
        let verbose = self.verbose;
        let ui = self.ui;
        if verbose {
            eprintln!(
                "[verbose] limits: {MAX_CONNECTIONS} concurrent connections, {MAX_REQUESTS_PER_CONN} requests per connection"
            );
            let interface = match ui {
                Ui::Simple => "simple",
                Ui::Styled => "styled",
            };
            eprintln!("[verbose] interface: {interface}");
        }
        let limiter = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        let mut incoming = self.listener.incoming();
        loop {
            let permit = limiter.clone().acquire_arc().await;
            match incoming.next().await {
                Some(Ok(stream)) => {
                    spawn(async move {
                        handle_connection(stream, verbose, ui).await;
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

async fn handle_connection(mut stream: AsyncTcpStream, verbose: bool, ui: Ui) {
    if verbose {
        match stream.peer_addr() {
            Ok(peer) => eprintln!("[verbose] connection from {peer}"),
            Err(_) => eprintln!("[verbose] connection with unknown peer"),
        }
    }

    let mut pending: Vec<u8> = Vec::new();
    for _ in 0..MAX_REQUESTS_PER_CONN {
        let Some(head) = read_request_head(&mut stream, &mut pending).await else {
            break;
        };
        if !handle_request(&mut stream, &head, verbose, ui).await {
            break;
        }
    }
    close_gracefully(&mut stream).await;

    if verbose {
        eprintln!("[verbose] connection closed");
    }
}

async fn handle_request(stream: &mut AsyncTcpStream, head: &[u8], verbose: bool, ui: Ui) -> bool {
    let started = Instant::now();
    let Some(Ok(line)) = head.lines().next() else {
        if verbose {
            eprintln!("[verbose] malformed request: empty request line");
        }
        return false;
    };
    let mut parts = line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        if verbose {
            eprintln!("[verbose] malformed request line {line:?}");
        }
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

    let head_only = method == "HEAD";

    if method != "GET" && method != "HEAD" {
        let response = Response::plain(StatusCode::METHOD_NOT_ALLOWED, "405 Method Not Allowed")
            .header(header::ALLOW, "GET, HEAD");
        let status = response.status();
        let len = response.content_length();
        let opts = WriteOptions {
            keep_alive: false,
            head_only,
        };
        let written = response.write_to(stream, opts).await;
        log_request(
            verbose,
            started,
            method,
            target,
            status,
            len,
            written.is_ok(),
        );
        return false;
    }

    let Some(url) = decode_path(target) else {
        if verbose {
            eprintln!("[verbose] malformed request target {target:?}");
        }
        return false;
    };

    let keep_alive = wants_keep_alive && !has_body;
    let response = build_response(&url, head, ui).await;
    let status = response.status();
    let len = response.content_length();
    let opts = WriteOptions {
        keep_alive,
        head_only,
    };
    let written = response.write_to(stream, opts).await;
    log_request(
        verbose,
        started,
        method,
        target,
        status,
        len,
        written.is_ok(),
    );
    written.is_ok() && keep_alive
}

fn log_request(
    verbose: bool,
    started: Instant,
    method: &str,
    target: &str,
    status: StatusCode,
    len: u64,
    wrote: bool,
) {
    if !verbose {
        return;
    }
    let millis = started.elapsed().as_secs_f64() * 1000.0;
    let note = if wrote { "" } else { " (write failed)" };
    eprintln!("[verbose] {method} {target} -> {status} ({len} B, {millis:.1} ms){note}");
}

async fn build_response(url: &str, head: &[u8], ui: Ui) -> Response {
    let load_url = url.to_string();
    let resource = spawn_blocking(move || io::load(&load_url)).await;

    match resource {
        io::Resource::NotFound => Response::plain(StatusCode::NOT_FOUND, "404 Not Found"),
        io::Resource::Dir(entries) => Response::new(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
            .body(Body::text(http::content(url, entries, ui))),
        io::Resource::File { file, len } => {
            let outcome = header_value(head, "range")
                .map(|v| parse_range(&v, len))
                .unwrap_or(RangeOutcome::Ignore);
            match outcome {
                RangeOutcome::Satisfiable(start, end) => Response::new(StatusCode::PARTIAL_CONTENT)
                    .header(header::CONTENT_TYPE, content_type(url))
                    .header(
                        header::CONTENT_RANGE,
                        format!("bytes {}-{}/{}", start, end, len),
                    )
                    .header(header::ACCEPT_RANGES, "bytes")
                    .body(Body::file(file, start, end - start + 1)),
                RangeOutcome::Unsatisfiable => Response::plain(
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    "416 Range Not Satisfiable",
                )
                .header(header::CONTENT_RANGE, format!("bytes */{}", len)),
                RangeOutcome::Ignore => Response::new(StatusCode::OK)
                    .header(header::CONTENT_TYPE, content_type(url))
                    .header(header::ACCEPT_RANGES, "bytes")
                    .body(Body::file(file, 0, len)),
            }
        }
    }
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
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "txt" | "md" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "apng" => "image/apng",
        "jpg" | "jpeg" | "jpe" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "ico" => "image/x-icon",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "ogv" => "video/ogg",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "flv" => "video/x-flv",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_type_recognises_previewable_media() {
        for (path, expected) in [
            ("/photo.png", "image/png"),
            ("/photo.JPG", "image/jpeg"),
            ("/photo.webp", "image/webp"),
            ("/icon.svg", "image/svg+xml"),
            ("/clip.mp4", "video/mp4"),
            ("/clip.WEBM", "video/webm"),
            ("/song.mp3", "audio/mpeg"),
            ("/song.wav", "audio/wav"),
            ("/song.m4a", "audio/mp4"),
        ] {
            assert_eq!(content_type(path), expected, "{path}");
        }
        assert_eq!(content_type("/data.bin"), "application/octet-stream");
        assert_eq!(content_type("/noextension"), "application/octet-stream");
    }
}
