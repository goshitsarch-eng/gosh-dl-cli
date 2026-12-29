//! Helpers shared by the integration tests.

use assert_cmd::Command;

pub fn gosh() -> Command {
    #[allow(deprecated)]
    Command::cargo_bin("gosh").unwrap()
}

/// Write an isolated config so tests never touch the user's real database.
/// TOML literal strings (single quotes) keep Windows backslash paths intact —
/// double-quoted strings would treat them as escape sequences.
pub fn temp_config(dir: &tempfile::TempDir) -> std::path::PathBuf {
    let config_path = dir.path().join("config.toml");
    let contents = format!(
        "[general]\ndownload_dir = '{}'\ndatabase_path = '{}'\n",
        dir.path().display(),
        dir.path().join("gosh.db").display()
    );
    std::fs::write(&config_path, contents).unwrap();
    config_path
}

pub struct HttpFixture {
    pub url: String,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[allow(dead_code)] // not every test file waits for a transfer
    pub started: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub file_requests: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl HttpFixture {
    pub fn new() -> Self {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done = stop.clone();
        let started = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let request_started = started.clone();
        let file_requests = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed_files = file_requests.clone();
        let worker = std::thread::spawn(move || {
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                let (mut stream, _) = match listener.accept() {
                    Ok(connection) => connection,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                        continue;
                    }
                    Err(e) => panic!("fixture accept: {e}"),
                };
                // Windows accept inherits the listener's nonblocking mode.
                // Read the complete request before replying or closing the socket.
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                    .unwrap();
                let mut request = Vec::new();
                let mut buf = [0; 1024];
                while !request.windows(4).any(|s| s == b"\r\n\r\n") {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => request.extend_from_slice(&buf[..n]),
                    }
                }
                let request = String::from_utf8_lossy(&request);
                let path = request.split_whitespace().nth(1).unwrap_or("");
                if path != "/files/" {
                    observed_files.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                if path == "/slow.bin" {
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 65536\r\nConnection: close\r\n\r\n",
                    );
                    if !request.starts_with("HEAD ") {
                        request_started.store(true, std::sync::atomic::Ordering::Relaxed);
                        for _ in 0..64 {
                            if done.load(std::sync::atomic::Ordering::Relaxed)
                                || stream.write_all(&[b'x'; 1024]).is_err()
                            {
                                break;
                            }
                            std::thread::sleep(std::time::Duration::from_millis(20));
                        }
                    }
                    continue;
                }
                let (status, body) = match path {
                    "/missing" => ("404 Not Found", "missing"),
                    "/files/" => ("200 OK", "<html><a href=\"file.bin\">file</a></html>"),
                    _ => ("200 OK", "verified CLI download\n"),
                };
                let content_type = if path == "/files/" {
                    "text/html"
                } else {
                    "application/octet-stream"
                };
                let header = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nContent-Type: {content_type}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(header.as_bytes());
                if !request.starts_with("HEAD ") {
                    let _ = stream.write_all(body.as_bytes());
                }
            }
        });
        Self {
            url,
            stop,
            started,
            file_requests,
            worker: Some(worker),
        }
    }
}

impl Drop for HttpFixture {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.worker.take().unwrap().join().unwrap();
    }
}

pub fn isolated_gosh(config: &std::path::Path) -> Command {
    isolated_gosh_with_retries(config, "1")
}

pub fn isolated_gosh_with_retries(config: &std::path::Path, retries: &str) -> Command {
    let mut cmd = gosh();
    cmd.args([
        "-c",
        config.to_str().unwrap(),
        "--color",
        "never",
        "--max-retries",
        retries,
    ])
    .timeout(std::time::Duration::from_secs(20));
    for key in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ] {
        cmd.env_remove(key);
    }
    cmd.env("NO_PROXY", "127.0.0.1");
    cmd
}
