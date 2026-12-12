//! 黑盒测试：命令行参数（--help / -d / -p / --verbose）、参数优先级与错误提示。
//! 和 http_test 一样，直接启动真实进程，不依赖内部实现。

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BIN: &str = env!("CARGO_BIN_EXE_sfileserver");
static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// 临时服务根目录，测试结束自动删除。
struct Root {
    path: PathBuf,
}

impl Root {
    fn new() -> Root {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "sfs-cli-{}-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed),
            stamp
        ));
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("hello.txt"), b"hello cli\n").unwrap();
        Root { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn display(&self) -> String {
        self.path.display().to_string()
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// 正在运行的服务子进程；析构时确保被杀掉。
struct Running {
    child: Child,
    port: u16,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wait_until_listening(child: &mut Child, port: u16) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            panic!("服务进程提前退出: {status}");
        }
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return;
        }
        if Instant::now() > deadline {
            panic!("服务在 5 秒内没有开始监听端口 {port}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// 用给定参数（以及可选环境变量）启动服务并等待监听。
fn run_server(port: u16, args: &[String], envs: &[(&str, &str)]) -> Running {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for (key, value) in envs {
        command.env(key, value);
    }
    let mut child = command.spawn().expect("启动服务进程失败");
    wait_until_listening(&mut child, port);
    Running { child, port }
}

fn serve(root: &Root, port: u16) -> Running {
    run_server(
        port,
        &[
            "-d".to_string(),
            root.display(),
            "-p".to_string(),
            port.to_string(),
        ],
        &[],
    )
}

fn http_get(port: u16, path: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("连接服务失败");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    stream.flush().unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).expect("读取响应失败");
    String::from_utf8_lossy(&buf).into_owned()
}

fn output_of(args: &[&str]) -> Output {
    Command::new(BIN).args(args).output().expect("运行进程失败")
}

fn stderr_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn stdout_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn help_long_prints_usage_to_stdout() {
    let output = output_of(&["--help"]);
    assert!(
        output.status.success(),
        "exit code: {:?}",
        output.status.code()
    );
    let stdout = stdout_of(&output);
    for needle in [
        "Usage: sfileserver",
        "--directory",
        "--port",
        "--verbose",
        "--simple",
        "--help",
    ] {
        assert!(
            stdout.contains(needle),
            "help is missing {needle:?}:\n{stdout}"
        );
    }
    assert!(stderr_of(&output).is_empty());
}

#[test]
fn help_short_prints_usage() {
    let output = output_of(&["-h"]);
    assert!(output.status.success());
    assert!(stdout_of(&output).contains("Usage: sfileserver"));
}

#[test]
fn directory_and_port_flags_serve_files() {
    let root = Root::new();
    let port = free_port();
    let server = serve(&root, port);

    let response = http_get(server.port, "/hello.txt");
    assert!(response.contains("200 OK"), "{response}");
    assert!(response.ends_with("hello cli\n"), "{response}");
}

#[test]
fn long_flags_with_equals_are_accepted() {
    let root = Root::new();
    let port = free_port();
    let _server = run_server(
        port,
        &[
            format!("--directory={}", root.display()),
            format!("--port={port}"),
        ],
        &[],
    );

    assert!(http_get(port, "/hello.txt").contains("200 OK"));
}

#[test]
fn environment_variables_remain_a_fallback() {
    let root = Root::new();
    let port = free_port();
    let _server = run_server(
        port,
        &[],
        &[("ROOT", &root.display()), ("PORT", &port.to_string())],
    );

    assert!(http_get(port, "/hello.txt").contains("200 OK"));
}

#[test]
fn command_line_beats_environment() {
    let root = Root::new();
    let port = free_port();
    let other_port = free_port();
    let missing = root.path().join("does-not-exist");

    let _server = run_server(
        port,
        &[
            "-d".to_string(),
            root.display(),
            "-p".to_string(),
            port.to_string(),
        ],
        &[
            ("ROOT", &missing.display().to_string()),
            ("PORT", &other_port.to_string()),
        ],
    );

    assert!(http_get(port, "/hello.txt").contains("200 OK"));
}

#[test]
fn invalid_port_exits_with_usage_error() {
    for raw in ["0", "70000", "abc"] {
        let output = output_of(&["--port", raw]);
        assert_eq!(output.status.code(), Some(2), "port {raw:?}");
        let stderr = stderr_of(&output);
        assert!(stderr.contains("invalid port"), "port {raw:?}: {stderr}");
        assert!(stderr.contains("1 and 65535"), "port {raw:?}: {stderr}");
        assert!(stderr.contains("--help"), "port {raw:?}: {stderr}");
    }
}

#[test]
fn missing_option_value_exits_with_usage_error() {
    for args in [&["--directory"][..], &["-p"][..]] {
        let output = output_of(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(
            stderr_of(&output).contains("requires a value"),
            "{args:?}: {}",
            stderr_of(&output)
        );
    }
}

#[test]
fn unknown_option_exits_with_usage_error() {
    let output = output_of(&["--nope"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr_of(&output).contains("unknown option '--nope'"));
}

#[test]
fn stray_positional_argument_is_rejected() {
    let output = output_of(&["some/path"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr_of(&output).contains("unexpected argument"));
}

#[test]
fn missing_directory_exits_with_a_clear_error() {
    let port = free_port();
    let missing = std::env::temp_dir().join(format!(
        "sfs-cli-missing-{}-{}",
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let output = output_of(&[
        "-d",
        &missing.display().to_string(),
        "-p",
        &port.to_string(),
    ]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = stderr_of(&output);
    assert!(stderr.contains("invalid directory"), "{stderr}");
}

#[test]
fn busy_port_exits_with_a_clear_error() {
    // 服务监听 0.0.0.0，所以占用通配地址才能真正撞上。
    let listener = TcpListener::bind("0.0.0.0:0").unwrap();
    let port = listener.local_addr().unwrap().port();

    let output = output_of(&["-p", &port.to_string()]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr_of(&output));
    assert!(
        stderr_of(&output).contains("cannot listen"),
        "{}",
        stderr_of(&output)
    );
}

#[test]
fn verbose_logs_each_request_to_stderr() {
    let root = Root::new();
    let port = free_port();

    let child = Command::new(BIN)
        .args(["-d", &root.display(), "-p", &port.to_string(), "--verbose"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("启动服务进程失败");

    // 保证断言失败时也会杀掉子进程，避免残留。
    struct Guard(Option<Child>);
    impl Guard {
        fn child(&mut self) -> &mut Child {
            self.0.as_mut().unwrap()
        }
        fn take(&mut self) -> Child {
            self.0.take().unwrap()
        }
    }
    impl Drop for Guard {
        fn drop(&mut self) {
            if let Some(child) = self.0.as_mut() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    let mut guard = Guard(Some(child));
    wait_until_listening(guard.child(), port);

    assert!(http_get(port, "/hello.txt").contains("200 OK"));
    std::thread::sleep(Duration::from_millis(200));

    let mut child = guard.take();
    let _ = child.kill();
    let output = child.wait_with_output().expect("收集服务输出失败");
    let stderr = stderr_of(&output);

    assert!(
        stderr.contains("GET /hello.txt -> 200 OK"),
        "verbose log is missing the request line:\n{stderr}"
    );
    assert!(stderr.contains("[verbose]"), "{stderr}");
}
