//! 黑盒测试：启动真实进程，用原始 TCP 直接说 HTTP。
//! 这样测的是"线上真实行为"，不依赖任何内部实现。

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Server {
    child: Child,
    port: u16,
    root: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn start() -> Server {
    start_with(&[])
}

/// 用额外命令行参数启动服务（例如 `-s`）。
fn start_with(args: &[&str]) -> Server {
    let port = free_port();
    let root = std::env::temp_dir().join(format!("sfs-test-{}-{}", std::process::id(), port));
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(root.join("a.txt"), b"hello\n").unwrap();
    std::fs::write(root.join("bin.dat"), [0u8, 1, 255, 254]).unwrap();
    std::fs::write(root.join("has space.txt"), b"space\n").unwrap();
    std::fs::write(root.join("sub/inner.txt"), b"inner\n").unwrap();
    // 内容已知的文件，便于断言字节区间
    let data: Vec<u8> = (0..100u8).collect();
    std::fs::write(root.join("data.bin"), &data).unwrap();
    // 媒体预览：内容不必是真实编码，测试只关心响应头和列表标记
    std::fs::write(root.join("pic.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    std::fs::write(root.join("clip.mp4"), b"\x00\x00\x00\x18ftypmp42").unwrap();
    std::fs::write(root.join("song.mp3"), b"ID3\x04\x00\x00\x00\x00\x00\x00").unwrap();

    let child = Command::new(env!("CARGO_BIN_EXE_sfileserver"))
        .args(args)
        .env("ROOT", &root)
        .env("PORT", port.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("启动服务进程失败");

    let deadline = Instant::now() + Duration::from_secs(5);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        if Instant::now() > deadline {
            panic!("服务在 5 秒内没有开始监听");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Server { child, port, root }
}

/// 发一个原始请求，返回 (响应头, body)
fn request(port: u16, method: &str, target: &str) -> (String, Vec<u8>) {
    request_with(port, method, target, &[])
}

/// 带自定义请求头的版本。
/// 默认带 `Connection: close`：本函数用 read_to_end 读到连接关闭，
/// 不关闭的话服务端会一直 hold 到空闲超时（10 秒）。
fn request_with(
    port: u16,
    method: &str,
    target: &str,
    headers: &[(&str, &str)],
) -> (String, Vec<u8>) {
    let mut req = format!("{method} {target} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n");
    for (name, value) in headers {
        req.push_str(&format!("{name}: {value}\r\n"));
    }
    req.push_str("\r\n");

    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(req.as_bytes()).unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).unwrap();
    let pos = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("响应里没有空行分隔");
    (
        String::from_utf8(buf[..pos].to_vec()).unwrap(),
        buf[pos + 4..].to_vec(),
    )
}

#[test]
fn serves_file_with_headers() {
    let s = start();
    let (head, body) = request(s.port, "GET", "/a.txt");
    assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
    assert!(
        head.contains("Content-Type: text/plain; charset=utf-8"),
        "{head}"
    );
    assert!(head.contains("Content-Length: 6"), "{head}");
    assert_eq!(body, b"hello\n");
}

#[test]
fn head_has_no_body_but_same_headers() {
    let s = start();
    let (get_head, get_body) = request(s.port, "GET", "/a.txt");
    let (head_head, head_body) = request(s.port, "HEAD", "/a.txt");
    assert_eq!(get_body.len(), 6);
    assert!(head_body.is_empty(), "HEAD 不应返回 body");
    assert_eq!(get_head, head_head);
}

#[test]
fn missing_file_is_404() {
    let s = start();
    let (head, body) = request(s.port, "GET", "/nope");
    assert!(head.starts_with("HTTP/1.1 404 Not Found"), "{head}");
    assert_eq!(body, b"404 Not Found");
}

#[test]
fn unsupported_method_is_405() {
    let s = start();
    let (head, body) = request(s.port, "POST", "/a.txt");
    assert!(
        head.starts_with("HTTP/1.1 405 Method Not Allowed"),
        "{head}"
    );
    assert!(head.contains("Allow: GET, HEAD"), "{head}");
    assert_eq!(body, b"405 Method Not Allowed");
}

#[test]
fn traversal_is_blocked() {
    let s = start();
    let (head, _) = request(s.port, "GET", "/../../../../etc/passwd");
    assert!(head.starts_with("HTTP/1.1 404 Not Found"), "{head}");
}

#[test]
fn percent_encoded_path_is_decoded() {
    let s = start();
    let (head, body) = request(s.port, "GET", "/has%20space.txt");
    assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
    assert_eq!(body, b"space\n");
}

#[test]
fn query_string_does_not_break_lookup() {
    let s = start();
    let (head, body) = request(s.port, "GET", "/a.txt?v=1");
    assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
    assert_eq!(body, b"hello\n");
}

#[test]
fn binary_file_is_byte_exact() {
    let s = start();
    let (head, body) = request(s.port, "GET", "/bin.dat");
    assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
    assert_eq!(body, [0u8, 1, 255, 254]);
}

#[test]
fn directory_listing_contains_entries_and_parent() {
    let s = start();
    let (head, body) = request(s.port, "GET", "/sub");
    assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
    assert!(
        head.contains("Content-Type: text/html; charset=utf-8"),
        "{head}"
    );
    let html = String::from_utf8(body).unwrap();
    assert!(html.contains("inner.txt"), "{html}");
    // 非根目录应有上一级入口
    assert!(html.contains("title=\"上级目录\""), "{html}");

    // 根目录不应有上一级
    let (_, root_body) = request(s.port, "GET", "/");
    let root_html = String::from_utf8(root_body).unwrap();
    assert!(!root_html.contains("title=\"上级目录\""), "{root_html}");
}

#[test]
fn directory_listing_is_styled_by_default() {
    let s = start();
    let (head, body) = request(s.port, "GET", "/");
    assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
    assert!(
        head.contains("Content-Type: text/html; charset=utf-8"),
        "{head}"
    );
    let html = String::from_utf8(body).unwrap();
    assert!(html.starts_with("<!DOCTYPE html>"), "{html}");
    assert!(html.contains("class=\"sidebar\""), "{html}");
    assert!(html.contains("class=\"crumbs\""), "{html}");
    assert!(html.contains("id=\"preview-text\""), "{html}");
}

#[test]
fn text_files_offer_preview_and_every_file_offers_download() {
    let s = start();
    let (_, body) = request(s.port, "GET", "/");
    let html = String::from_utf8(body).unwrap();
    // 文本文件：预览 + 下载
    assert!(html.contains("data-preview=\"/a.txt\""), "{html}");
    assert!(
        html.contains("href=\"/a.txt\" download=\"a.txt\""),
        "{html}"
    );
    // 二进制文件：只有下载
    assert!(
        html.contains("href=\"/bin.dat\" download=\"bin.dat\""),
        "{html}"
    );
    assert!(!html.contains("data-preview=\"/bin.dat\""), "{html}");
    // 目录没有下载
    assert!(!html.contains("download=\"sub\""), "{html}");
}

#[test]
fn spaces_in_file_names_are_encoded_in_actions() {
    let s = start();
    let (_, body) = request(s.port, "GET", "/");
    let html = String::from_utf8(body).unwrap();
    assert!(html.contains("data-preview=\"/has%20space.txt\""), "{html}");
    assert!(html.contains("download=\"has space.txt\""), "{html}");
}

#[test]
fn media_files_offer_preview_with_their_kind() {
    let s = start();
    let (_, body) = request(s.port, "GET", "/");
    let html = String::from_utf8(body).unwrap();
    assert!(
        html.contains("data-preview=\"/pic.png\" data-preview-kind=\"image\""),
        "{html}"
    );
    assert!(
        html.contains("data-preview=\"/clip.mp4\" data-preview-kind=\"video\""),
        "{html}"
    );
    assert!(
        html.contains("data-preview=\"/song.mp3\" data-preview-kind=\"audio\""),
        "{html}"
    );
    // 媒体仍然可以下载
    assert!(html.contains("download=\"clip.mp4\""), "{html}");
    assert!(html.contains("download=\"song.mp3\""), "{html}");
}

#[test]
fn media_files_are_served_with_browser_playable_content_types() {
    let s = start();
    for (path, expected) in [
        ("/pic.png", "image/png"),
        ("/clip.mp4", "video/mp4"),
        ("/song.mp3", "audio/mpeg"),
    ] {
        let (head, _) = request(s.port, "GET", path);
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{path}: {head}");
        assert!(
            head.contains(&format!("Content-Type: {expected}")),
            "{path}: {head}"
        );
    }
}

#[test]
fn video_range_requests_are_satisfiable_for_seeking() {
    let s = start();
    let (head, body) = request_with(s.port, "GET", "/clip.mp4", &[("Range", "bytes=4-7")]);
    assert!(head.starts_with("HTTP/1.1 206 Partial Content"), "{head}");
    assert!(head.contains("Content-Range: bytes 4-7/12"), "{head}");
    assert_eq!(body, b"ftyp");
}

#[test]
fn simple_flag_accepts_long_and_short_forms() {
    for args in [&["--simple"][..], &["-s"][..]] {
        let s = start_with(args);
        let (head, body) = request(s.port, "GET", "/");
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{args:?}: {head}");
        let html = String::from_utf8(body).unwrap();
        assert!(!html.contains("<!DOCTYPE html>"), "{args:?}: {html}");
        assert!(!html.contains("<a class="), "{args:?}: {html}");
        assert!(html.contains(">a.txt</a>"), "{args:?}: {html}");
        assert!(html.contains(">/sub/</a>"), "{args:?}: {html}");
    }
}

#[test]
fn file_response_advertises_accept_ranges() {
    let s = start();
    let (head, _) = request(s.port, "GET", "/data.bin");
    assert!(head.contains("Accept-Ranges: bytes"), "{head}");
}

#[test]
fn range_returns_206_with_content_range() {
    let s = start();
    let (head, body) = request_with(s.port, "GET", "/data.bin", &[("Range", "bytes=10-19")]);
    assert!(head.starts_with("HTTP/1.1 206 Partial Content"), "{head}");
    assert!(head.contains("Content-Range: bytes 10-19/100"), "{head}");
    assert!(head.contains("Content-Length: 10"), "{head}");
    assert_eq!(body, (10..20u8).collect::<Vec<u8>>());
}

#[test]
fn range_suffix_returns_tail() {
    let s = start();
    let (head, body) = request_with(s.port, "GET", "/data.bin", &[("Range", "bytes=-5")]);
    assert!(head.starts_with("HTTP/1.1 206 Partial Content"), "{head}");
    assert!(head.contains("Content-Range: bytes 95-99/100"), "{head}");
    assert_eq!(body, (95..100u8).collect::<Vec<u8>>());
}

#[test]
fn range_open_ended_reads_to_eof() {
    let s = start();
    let (head, body) = request_with(s.port, "GET", "/data.bin", &[("Range", "bytes=95-")]);
    assert!(head.starts_with("HTTP/1.1 206 Partial Content"), "{head}");
    assert!(head.contains("Content-Range: bytes 95-99/100"), "{head}");
    assert_eq!(body, (95..100u8).collect::<Vec<u8>>());
}

#[test]
fn range_end_beyond_eof_is_clamped() {
    let s = start();
    let (head, body) = request_with(s.port, "GET", "/data.bin", &[("Range", "bytes=90-9999")]);
    assert!(head.starts_with("HTTP/1.1 206 Partial Content"), "{head}");
    assert!(head.contains("Content-Range: bytes 90-99/100"), "{head}");
    assert_eq!(body, (90..100u8).collect::<Vec<u8>>());
}

#[test]
fn unsatisfiable_range_is_416() {
    let s = start();
    let (head, body) = request_with(s.port, "GET", "/data.bin", &[("Range", "bytes=200-300")]);
    assert!(
        head.starts_with("HTTP/1.1 416 Range Not Satisfiable"),
        "{head}"
    );
    // RFC 9110: `Content-Range: bytes */<length>`
    assert!(
        head.contains("Content-Range: bytes */100"),
        "缺少合法的 Content-Range: {head}"
    );
    assert_eq!(body, b"416 Range Not Satisfiable");
}

#[test]
fn multiple_ranges_are_ignored() {
    let s = start();
    let (head, body) = request_with(s.port, "GET", "/data.bin", &[("Range", "bytes=0-1,5-6")]);
    assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
    assert_eq!(body.len(), 100);
}

#[test]
fn malformed_range_is_ignored() {
    let s = start();
    let (head, body) = request_with(s.port, "GET", "/data.bin", &[("Range", "items=0-1")]);
    assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
    assert_eq!(body.len(), 100);
}

#[test]
fn head_with_range_has_no_body() {
    let s = start();
    let (head, body) = request_with(s.port, "HEAD", "/data.bin", &[("Range", "bytes=10-19")]);
    assert!(head.starts_with("HTTP/1.1 206 Partial Content"), "{head}");
    assert!(head.contains("Content-Range: bytes 10-19/100"), "{head}");
    assert!(body.is_empty(), "HEAD 不应返回 body");
}

#[test]
fn range_ignored_for_directory() {
    let s = start();
    let (head, _) = request_with(s.port, "GET", "/sub", &[("Range", "bytes=0-1")]);
    assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
}

/// 一条可以发多次请求的连接，内部保留"读多了"的字节
struct Conn {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl Conn {
    fn new(port: u16) -> Conn {
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        Conn {
            stream,
            buf: Vec::new(),
        }
    }

    fn send(&mut self, raw: &str) {
        self.stream.write_all(raw.as_bytes()).unwrap();
    }

    fn fill(&mut self) {
        let mut chunk = [0u8; 4096];
        let n = self.stream.read(&mut chunk).unwrap();
        assert!(n > 0, "连接被提前关闭");
        self.buf.extend_from_slice(&chunk[..n]);
    }

    /// 按 Content-Length 精确读出一个响应，多读的字节留给下一次
    fn response(&mut self) -> (String, Vec<u8>) {
        let head_end = loop {
            if let Some(pos) = self.buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
            self.fill();
        };
        let head = String::from_utf8(self.buf[..head_end].to_vec()).unwrap();
        let len = head
            .split("\r\n")
            .find_map(|line| line.strip_prefix("Content-Length: "))
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(0);
        self.buf.drain(..head_end + 4);
        while self.buf.len() < len {
            self.fill();
        }
        let body = self.buf[..len].to_vec();
        self.buf.drain(..len);
        (head, body)
    }

    fn expect_closed(&mut self) {
        let mut chunk = [0u8; 16];
        let n = self.stream.read(&mut chunk).unwrap();
        assert_eq!(n, 0, "期望连接关闭，但仍收到数据");
    }
}

#[test]
fn keep_alive_serves_two_requests_on_one_connection() {
    let s = start();
    let mut c = Conn::new(s.port);

    c.send("GET /a.txt HTTP/1.1\r\nHost: x\r\n\r\n");
    let (head1, body1) = c.response();
    assert!(head1.contains("Connection: keep-alive"), "{head1}");
    assert_eq!(body1, b"hello\n");

    c.send("GET /a.txt HTTP/1.1\r\nHost: x\r\n\r\n");
    let (head2, body2) = c.response();
    assert!(head2.contains("Connection: keep-alive"), "{head2}");
    assert_eq!(body2, b"hello\n");
}

#[test]
fn pipelined_requests_are_both_answered() {
    let s = start();
    let mut c = Conn::new(s.port);
    // 一个报文里塞两个请求：第二个请求可能与第一个响应同时到达服务端
    c.send("GET /a.txt HTTP/1.1\r\nHost: x\r\n\r\nGET /bin.dat HTTP/1.1\r\nHost: x\r\n\r\n");

    let (head1, body1) = c.response();
    assert!(head1.starts_with("HTTP/1.1 200 OK"), "{head1}");
    assert_eq!(body1, b"hello\n");

    let (head2, body2) = c.response();
    assert!(head2.starts_with("HTTP/1.1 200 OK"), "{head2}");
    assert_eq!(body2, [0u8, 1, 255, 254]);
}

#[test]
fn connection_close_is_honored() {
    let s = start();
    let mut c = Conn::new(s.port);
    c.send("GET /a.txt HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
    let (head, body) = c.response();
    assert!(head.contains("Connection: close"), "{head}");
    assert_eq!(body, b"hello\n");
    c.expect_closed();
}

#[test]
fn request_with_body_closes_connection() {
    let s = start();
    let mut c = Conn::new(s.port);
    // 我们不消费请求体：带 body 的请求必须回完就关，否则 body 会被当成下一个请求
    c.send("POST /a.txt HTTP/1.1\r\nHost: x\r\nContent-Length: 3\r\n\r\nabc");
    let (head, _) = c.response();
    assert!(head.starts_with("HTTP/1.1 405"), "{head}");
    assert!(head.contains("Connection: close"), "{head}");
    c.expect_closed();
}
