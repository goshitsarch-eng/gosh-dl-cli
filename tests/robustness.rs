//! Mistakes, bad input, and interruptions: what `gosh` does when things do
//! not go as planned. Each test describes a defect of 0.7.0 unless noted.

mod common;

use assert_cmd::Command;
use common::{gosh, isolated_gosh, temp_config, HttpFixture};
use predicates::prelude::*;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Handler = dyn Fn(&str, &mut TcpStream) + Send + Sync;

/// An HTTP server that hands each request to a closure, on its own thread.
struct Server {
    url: String,
    stop: Arc<AtomicBool>,
}

impl Server {
    fn start(handler: impl Fn(&str, &mut TcpStream) + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let handler: Arc<Handler> = Arc::new(handler);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(Ordering::Relaxed) {
                    return;
                }
                let (Ok(mut stream), handler) = (stream, handler.clone()) else {
                    return;
                };
                std::thread::spawn(move || {
                    let mut request = Vec::new();
                    let mut buf = [0; 1024];
                    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                        match stream.read(&mut buf) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => request.extend_from_slice(&buf[..n]),
                        }
                    }
                    handler(&String::from_utf8_lossy(&request), &mut stream);
                });
            }
        });
        Self { url, stop }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.url.trim_start_matches("http://"));
    }
}

fn respond(request: &str, stream: &mut TcpStream, headers: &str, body: &[u8]) {
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
        body.len()
    );
    if !request.starts_with("HEAD ") {
        let _ = stream.write_all(body);
    }
}

fn json(command: &mut Command) -> serde_json::Value {
    let output = command.assert().success().get_output().stdout.clone();
    serde_json::from_slice(&output).unwrap()
}

fn saved(config: &Path) -> Vec<serde_json::Value> {
    let list = json(isolated_gosh(config).args(["--output", "json", "list"]));
    list.as_array().unwrap().clone()
}

/// Save a download without starting it, and return its ID.
fn add(config: &Path, url: &str) -> String {
    let added = json(isolated_gosh(config).args(["--output", "json", "add", url]));
    added[0]["id"].as_str().unwrap().to_string()
}

const PIECE: &[u8] = b"aaaaaaaaaaaaaaaaaaaa"; // a hash nothing matches

fn torrent(dir: &Path, name: &str, comment: &str) -> std::path::PathBuf {
    let mut data = format!("d7:comment{}:{comment}4:infod", comment.len()).into_bytes();
    data.extend(format!("6:lengthi5e4:name{}:{name}", name.len()).bytes());
    data.extend(b"12:piece lengthi16384e6:pieces20:");
    data.extend(PIECE);
    data.extend(b"ee");
    let path = dir.join("test.torrent");
    std::fs::write(&path, data).unwrap();
    path
}

/// Start `gosh` in the background, signal it once `ready` holds, and return
/// its exit code.
#[cfg(unix)]
fn run_until(config: &Path, args: &[&str], signal: &str, ready: impl Fn() -> bool) -> Option<i32> {
    let mut child = std::process::Command::new(assert_cmd::cargo::cargo_bin("gosh"))
        .args(["-c", config.to_str().unwrap()])
        .args(["--no-dht", "--no-pex", "--no-lpd"])
        .args(args)
        .envs([("NO_PROXY", "127.0.0.1")])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut signalled = false;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(signalled, "ended by itself: {status}");
            return status.code();
        }
        if !signalled && ready() {
            signalled = true;
            let pid = child.id().to_string();
            let kill = std::process::Command::new("kill")
                .args([signal, &pid])
                .status();
            assert!(kill.unwrap().success());
        }
        if Instant::now() > deadline {
            child.kill().ok();
            child.wait().ok();
            panic!("still running (signalled: {signalled})");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

// --- IDs, confirmation, batches ---------------------------------------------

#[test]
fn an_empty_id_selects_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    add(&config, "http://127.0.0.1:9/only");
    // e.g. `gosh cancel "$UNSET" -y --delete`
    for command in [
        vec!["cancel", "", "-y", "--delete"],
        vec!["pause", " "],
        vec!["status", ""],
        vec!["verify", ""],
    ] {
        isolated_gosh(&config)
            .args(&command)
            .assert()
            .code(1)
            .stderr(predicate::str::contains("ID is empty"));
    }
    assert_eq!(saved(&config).len(), 1);
}

#[test]
fn an_unconfirmed_cancel_is_a_failure_and_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    let id = add(&config, "http://127.0.0.1:9/file");
    for command in [
        vec!["cancel", &id],
        vec!["cancel-all"],
        vec!["cancel", "all"],
    ] {
        isolated_gosh(&config)
            .args(&command)
            .write_stdin("")
            .assert()
            .code(1)
            .stdout("")
            .stderr(predicate::str::contains("nothing was changed"));
    }
    assert_eq!(saved(&config).len(), 1);
    // Naming a download twice cancels it once, without an error.
    isolated_gosh(&config)
        .args(["cancel", &id, &id[..8]])
        .write_stdin("y\n")
        .assert()
        .success();
    assert_eq!(saved(&config).len(), 0);
}

#[test]
fn an_unanswered_question_ends_its_line() {
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    let id = add(&config, "http://127.0.0.1:9/file");
    isolated_gosh(&config)
        .args(["cancel", &id])
        .write_stdin("")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("[y/N] \nerror: Not confirmed"));
}

#[test]
fn a_mistake_in_the_list_saves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    isolated_gosh(&config)
        .args(["add", "-"])
        .write_stdin("http://127.0.0.1:9/a\nnot a url\n")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("not a url"));
    assert_eq!(saved(&config).len(), 0);
}

#[test]
fn a_refused_input_does_not_hide_the_accepted_ones() {
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    let bad = dir.path().join("bad.torrent");
    std::fs::write(&bad, "not a torrent").unwrap();
    let bad = bad.to_str().unwrap();
    let output = isolated_gosh(&config)
        .args(["--output", "json", "add"])
        .args(["http://127.0.0.1:9/a", bad, "http://127.0.0.1:9/b"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("bad.torrent: "))
        .get_output()
        .stdout
        .clone();
    let added: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(added.as_array().unwrap().len(), 2);
    assert_eq!(saved(&config).len(), 2);
    isolated_gosh(&config).args(["add", bad]).assert().code(2);
}

#[test]
fn every_command_that_changes_a_download_speaks_json() {
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    let id = add(&config, "http://127.0.0.1:9/file");
    let run = |args: &[&str]| json(isolated_gosh(&config).args(["--output", "json"]).args(args));

    assert_eq!(run(&["priority", &id, "high"])["priority"], "high");
    let limits = run(&["limit", &id, "--down", "1.5M"]);
    assert_eq!(limits["download_limit"], 3 << 19);
    assert!(limits["upload_limit"].is_null());
    assert_eq!(run(&["cancel", &id, "-y"])["succeeded"][0], id);

    // Pausing what is paused already fails, but still as JSON
    let id = add(&config, "http://127.0.0.1:9/file");
    let paused = isolated_gosh(&config)
        .args(["--output", "json", "pause", &id])
        .assert()
        .get_output()
        .stdout
        .clone();
    let paused: serde_json::Value = serde_json::from_slice(&paused).unwrap();
    assert!(paused["failed"].is_array());
}

// --- Output -----------------------------------------------------------------

#[test]
#[cfg(unix)]
fn a_reader_that_stops_early_is_not_a_crash() {
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    add(&config, "http://127.0.0.1:9/file");
    let run = |stdout: std::process::Stdio, close: bool| {
        let mut child = std::process::Command::new(assert_cmd::cargo::cargo_bin("gosh"))
            .args(["-c", config.to_str().unwrap(), "list"])
            .stdout(stdout)
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        if close {
            drop(child.stdout.take()); // like `| head -0`
        }
        let output = child.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        (output.status.code(), stderr)
    };
    assert_eq!(
        run(std::process::Stdio::piped(), true),
        (Some(0), String::new())
    );

    // Output that is lost for any other reason must not look like success.
    if let Ok(full) = std::fs::File::options().write(true).open("/dev/full") {
        let (code, stderr) = run(full.into(), false);
        assert_eq!(code, Some(1), "{stderr}");
        assert!(stderr.contains("Failed to write the output"), "{stderr}");
    }
}

#[test]
fn text_from_a_torrent_cannot_control_the_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    let path = torrent(dir.path(), "a\u{1b}]0;title\u{7}b", "x\u{1b}[2Jy\u{9b}31m");
    let path = path.to_str().unwrap();
    let harmless =
        || predicate::function(|out: &str| !out.contains(|c: char| c.is_control() && c != '\n'));
    for args in [
        vec!["info", path],
        vec!["--output", "json", "info", path],
        vec!["add", path],
        vec!["list"],
    ] {
        isolated_gosh(&config)
            .args(&args)
            .assert()
            .success()
            .stdout(harmless())
            .stderr(harmless());
    }
    // JSON keeps the exact text, escaped.
    let info = json(isolated_gosh(&config).args(["--output", "json", "info", path]));
    assert_eq!(info["comment"], "x\u{1b}[2Jy\u{9b}31m");
}

#[test]
fn redirected_errors_have_no_color_codes() {
    let run = |color: &str| {
        let output = gosh()
            .args(["--color", color, "add", "ftp://host/file"])
            .env_remove("NO_COLOR")
            .env("TERM", "xterm")
            .assert()
            .code(1)
            .get_output()
            .stderr
            .clone();
        String::from_utf8(output).unwrap().contains('\x1b')
    };
    assert!(!run("auto"));
    assert!(run("always"));
}

#[test]
fn quiet_prints_errors_and_requested_data_only() {
    let fixture = HttpFixture::new();
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    let quiet = |args: &[&str]| isolated_gosh(&config).arg("-q").args(args).assert();
    let url = format!("{}/file", fixture.url);

    quiet(&["add", &url]).success().stdout("").stderr("");
    quiet(&[&url]).success().stdout("").stderr("");
    let id = saved(&config)[0]["id"].as_str().unwrap().to_string();
    quiet(&["list"])
        .success()
        .stdout(predicate::str::contains("file"));
    quiet(&["cancel", &id, "-y"])
        .success()
        .stdout("")
        .stderr("");
    quiet(&[&format!("{}/missing", fixture.url)])
        .code(2)
        .stderr(predicate::str::contains("404"));
}

#[test]
fn a_failure_is_explained_without_a_terminal() {
    let fixture = HttpFixture::new();
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    let missing = format!("{}/missing", fixture.url);
    for args in [vec![missing.as_str()], vec!["add", "--wait", &missing]] {
        isolated_gosh(&config)
            .args(args)
            .assert()
            .code(2)
            .stderr(predicate::str::contains("/missing: ").and(predicate::str::contains("404")));
    }
    let id = saved(&config)[0]["id"].as_str().unwrap().to_string();
    isolated_gosh(&config)
        .args(["resume", &id])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("404"));

    // One of two files of a mirror
    let server = Server::start(|request, stream| match request.split(' ').nth(1) {
        Some("/d/") => {
            let links = b"<a href=\"ok\">ok</a> <a href=\"gone\">gone</a>";
            respond(request, stream, "Content-Type: text/html\r\n", links)
        }
        Some("/d/ok") => respond(request, stream, "", b"ok"),
        _ => {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        }
    });
    isolated_gosh(&config)
        .args(["mirror", &format!("{}/d/", server.url)])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("/d/gone: ").and(predicate::str::contains("404")));
}

#[test]
fn the_interface_refuses_to_start_without_a_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    isolated_gosh(&config)
        .assert()
        .code(1)
        .stdout("")
        .stderr(predicate::str::contains("terminal").or(predicate::str::contains("TUI not")));
}

// --- Options ----------------------------------------------------------------

#[test]
fn an_impossible_checksum_is_refused_before_the_download() {
    let fixture = HttpFixture::new();
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    let url = format!("{}/file", fixture.url);
    isolated_gosh(&config)
        .args(["--checksum", "sha256:abc", &url])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("64 hexadecimal digits"));
    assert_eq!(fixture.file_requests.load(Ordering::Relaxed), 0);
}

#[test]
fn options_for_one_file_are_refused_where_they_cannot_apply() {
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    let metalink = dir.path().join("x.meta4");
    std::fs::write(&metalink, "<metalink/>").unwrap();
    let torrent = torrent(dir.path(), "name", "");
    let checksum = format!("md5:{}", "0".repeat(32));
    for option in [["--checksum", checksum.as_str()], ["-o", "name"]] {
        for inputs in [
            vec!["http://127.0.0.1:9/a", "http://127.0.0.1:9/b"],
            vec![metalink.to_str().unwrap()],
            vec![torrent.to_str().unwrap()],
        ] {
            isolated_gosh(&config)
                .arg("add")
                .args(option)
                .args(&inputs)
                .assert()
                .code(1)
                .stderr(predicate::str::contains("Cannot use"));
        }
    }
    assert_eq!(saved(&config).len(), 0);
}

#[test]
fn speeds_are_understood_or_explained() {
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    let add = |speed: &str| {
        isolated_gosh(&config)
            .args(["add", "--max-speed", speed, "http://127.0.0.1:9/f"])
            .assert()
    };
    add("1.5M").success();
    add("10MB").success();
    add("fast")
        .code(1)
        .stderr(predicate::str::contains("such as 500K or 1.5M"));
}

/// New in 0.8.0
#[test]
fn a_speed_limit_set_later_applies() {
    let server = Server::start(|request, stream| respond(request, stream, "", &[7; 160 * 1024]));
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    let id = add(&config, &format!("{}/file", server.url));
    isolated_gosh(&config).args(["limit", &id]).assert().code(2);
    isolated_gosh(&config)
        .args(["limit", &id, "--down", "64K"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "download 64.0 KB/s, upload unlimited",
        ));
    let start = Instant::now();
    isolated_gosh(&config)
        .args(["resume", &id])
        .assert()
        .success();
    assert!(
        start.elapsed() > Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );
}

/// New in 0.8.0
#[test]
fn the_server_can_name_the_file() {
    let server = Server::start(|request, stream| {
        let header = "Content-Disposition: attachment; filename=\"report.pdf\"\r\n";
        respond(request, stream, header, b"data")
    });
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    let url = format!("{}/get.php?id=7", server.url);
    isolated_gosh(&config).arg(&url).assert().success();
    assert!(dir.path().join("get.php").exists());
    isolated_gosh(&config)
        .args(["--content-disposition", &url])
        .assert()
        .success();
    assert!(dir.path().join("report.pdf").exists());
}

#[test]
fn a_mirror_keeps_credentials_to_its_own_host() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let other = Server::start(move |request, stream| {
        let secret = request.to_lowercase().contains("x-token: secret");
        log.lock().unwrap().push(secret);
        respond(request, stream, "", b"file")
    });
    let link = format!("<a href=\"{}/file.bin\">file</a>", other.url);
    let root = Server::start(move |request, stream| {
        respond(
            request,
            stream,
            "Content-Type: text/html\r\n",
            link.as_bytes(),
        )
    });
    let url = format!("{}/", root.url);
    for (extra, shared) in [(None, false), (Some("--share-headers"), true)] {
        let dir = tempfile::tempdir().unwrap();
        let config = temp_config(&dir);
        isolated_gosh(&config)
            .args(["mirror", "--span-hosts", "-H", "X-Token: secret"])
            .args(extra)
            .arg(&url)
            .assert()
            .success();
        let seen = std::mem::take(&mut *seen.lock().unwrap());
        assert!(!seen.is_empty());
        assert!(seen.iter().all(|s| *s == shared), "{extra:?}: {seen:?}");
    }
    // On its own the option would do nothing.
    gosh()
        .args(["mirror", "--share-headers", &url])
        .assert()
        .code(2);
}

// --- Configuration ----------------------------------------------------------

#[test]
fn a_config_file_with_a_mistake_can_be_repaired() {
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    let good = std::fs::read_to_string(&config).unwrap();
    let set = |key: &str, value: &str| {
        isolated_gosh(&config)
            .args(["config", "set", key, value])
            .assert()
    };
    // A value out of range, and one of the wrong type
    let broken = format!("{good}log_level = \"loud\" # hm\n[engine]\nmax_peers = \"many\"\n");
    std::fs::write(&config, &broken).unwrap();
    isolated_gosh(&config).arg("list").assert().code(1);
    isolated_gosh(&config)
        .args(["config", "path"])
        .assert()
        .success()
        .stdout(format!("{}\n", config.display()));
    set("engine.max_peers", "20")
        .success()
        .stderr(predicate::str::contains("log_level"));
    isolated_gosh(&config).arg("list").assert().code(1).stderr(
        predicate::str::contains("gosh config set").and(predicate::str::contains("log_level")),
    );
    set("general.log_level", "info").success().stderr("");
    isolated_gosh(&config).arg("list").assert().success();
    // Only those two values were touched, not even the comment.
    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        broken
            .replace("\"loud\"", "\"info\"")
            .replace("\"many\"", "20")
    );
    // A bad new value is still refused.
    set("engine.max_peers", "0").code(1);
    set("engine.max_peers", "x")
        .code(1)
        .stderr(predicate::str::contains("Expected a number, got 'x'"));
}

#[test]
fn a_config_file_that_is_not_there_is_mentioned() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("typo.toml");
    // Not the real home: without a config the default storage is used.
    gosh()
        .args(["-c", missing.to_str().unwrap(), "list"])
        .env("HOME", dir.path())
        .env("XDG_DATA_HOME", dir.path().join("data"))
        .env("XDG_CONFIG_HOME", dir.path().join("config"))
        .env("LOCALAPPDATA", dir.path())
        .env("APPDATA", dir.path())
        .assert()
        .success()
        .stderr(predicate::str::contains("typo.toml does not exist"));
}

#[test]
fn an_empty_proxy_variable_means_no_proxy() {
    let fixture = HttpFixture::new();
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    isolated_gosh(&config)
        .env("HTTPS_PROXY", "")
        .arg(format!("{}/file", fixture.url))
        .assert()
        .success();
}

#[test]
#[cfg(unix)]
fn directories_do_not_depend_on_where_gosh_was_started() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let config = home.join("config.toml");
    let database = home.join("gosh.db");
    std::fs::write(
        &config,
        format!(
            "[general]\ndownload_dir = '~/Downloads'\ndatabase_path = '{}'\n",
            database.display()
        ),
    )
    .unwrap();
    let work = home.join("work");
    std::fs::create_dir(&work).unwrap();
    for extra in [vec![], vec!["-d", "sub"], vec!["--dir=~/other"]] {
        isolated_gosh(&config)
            .env("HOME", &home)
            .current_dir(&work)
            .arg("add")
            .args(extra)
            .arg("http://127.0.0.1:9/file")
            .assert()
            .success();
    }
    let mut dirs: Vec<_> = saved(&config)
        .iter()
        .map(|d| d["metadata"]["save_dir"].as_str().unwrap().to_string())
        .collect();
    dirs.sort();
    let expected = [home.join("Downloads"), home.join("other"), work.join("sub")];
    assert_eq!(dirs, expected.map(|p| p.display().to_string()));
    assert!(!work.join("~").exists());
}

// --- Interruptions ----------------------------------------------------------

/// Serves `/file` with range support: slowly until `fast` is set.
#[cfg(unix)]
struct Ranged {
    server: Server,
    fast: Arc<AtomicBool>,
    served: Arc<AtomicUsize>,
    body: Arc<Vec<u8>>,
}

#[cfg(unix)]
fn ranged() -> Ranged {
    let body: Arc<Vec<u8>> = Arc::new((0..3_000_000u32).map(|i| (i % 251) as u8).collect());
    let fast = Arc::new(AtomicBool::new(false));
    let served = Arc::new(AtomicUsize::new(0));
    let (data, quick, count) = (body.clone(), fast.clone(), served.clone());
    let server = Server::start(move |request, stream| {
        let lower = request.to_lowercase();
        let range = lower.split("range: bytes=").nth(1);
        let range = range.and_then(|r| r.lines().next()?.split_once('-'));
        let (from, to) = match range {
            Some((from, to)) => (
                from.parse().unwrap(),
                to.trim().parse().unwrap_or(data.len() - 1),
            ),
            None => (0, data.len() - 1),
        };
        let status = if range.is_some() {
            "206 Partial"
        } else {
            "200 OK"
        };
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{to}/{}\r\n\
             Accept-Ranges: bytes\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n",
            to - from + 1,
            data.len()
        );
        if request.starts_with("HEAD ") {
            return;
        }
        for chunk in data[from..=to].chunks(16 * 1024) {
            if stream.write_all(chunk).is_err() {
                return;
            }
            count.fetch_add(chunk.len(), Ordering::Relaxed);
            if !quick.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    });
    Ranged {
        server,
        fast,
        served,
        body,
    }
}

#[test]
#[cfg(unix)]
fn running_the_same_command_again_continues_the_download() {
    let Ranged {
        server,
        fast,
        served,
        body,
    } = ranged();
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    let url = format!("{}/file.bin", server.url);
    let enough = || served.load(Ordering::Relaxed) > 600_000;
    assert_eq!(run_until(&config, &[&url], "-INT", enough), Some(130));
    let before = saved(&config);
    assert_eq!(before.len(), 1);

    fast.store(true, Ordering::Relaxed);
    served.store(0, Ordering::Relaxed);
    isolated_gosh(&config)
        .arg(&url)
        .assert()
        .success()
        .stderr(predicate::str::contains("Continuing saved download"));
    let after = saved(&config);
    assert_eq!(after.len(), 1, "no second entry");
    assert_eq!(after[0]["id"], before[0]["id"]);
    assert_eq!(after[0]["state"]["state"], "completed");
    assert!(served.load(Ordering::Relaxed) < body.len(), "started over");
    assert_eq!(std::fs::read(dir.path().join("file.bin")).unwrap(), *body);
    assert!(!dir.path().join("file.bin.part").exists());

    // It is finished now, so the next run downloads it anew.
    isolated_gosh(&config).arg(&url).assert().success();
    assert_eq!(saved(&config).len(), 2);
}

/// Not a defect: the limits of continuing.
#[test]
fn only_the_same_download_is_continued() {
    let fixture = HttpFixture::new();
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    let url = format!("{}/file", fixture.url);
    let run = |args: &[&str]| {
        let output = isolated_gosh(&config).args(args).arg(&url).assert();
        let output = output.success().get_output().stderr.clone();
        String::from_utf8(output).unwrap().contains("Continuing")
    };
    add(&config, &url);
    let other = dir.path().join("other");
    for different in [
        ["-H", "X-A: b"],
        ["-o", "name"],
        ["--cookie", "a=b"],
        ["--referer", "http://a/"],
        ["--user-agent", "x"],
        ["-d", other.to_str().unwrap()],
    ] {
        assert!(!run(&different), "{different:?}");
    }

    // Another process may be the one downloading it.
    let lock = dir.path().join("gosh.db.lock");
    let lock = std::fs::File::options().write(true).open(lock).unwrap();
    lock.lock().unwrap();
    assert!(!run(&[]));
    isolated_gosh(&config)
        .args(["resume", &saved(&config)[0]["id"].as_str().unwrap()[..8]])
        .assert()
        .stderr(predicate::str::contains("another gosh process"));
    drop(lock);

    add(&config, &url);
    assert!(run(&["--max-speed", "10M"]));
}

/// 0.7.0 started a second copy; the 0.8.0 engine refuses to.
#[test]
#[cfg(unix)]
fn an_interrupted_torrent_can_be_started_again() {
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    let path = torrent(dir.path(), "payload", "");
    let path = path.to_str().unwrap();
    for _ in 0..2 {
        let start = Instant::now();
        let running = || start.elapsed() > Duration::from_millis(1500);
        assert_eq!(run_until(&config, &[path], "-INT", running), Some(130));
        let list = saved(&config);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["state"]["state"], "paused");
    }
    // Saving it once more names the entry it already has.
    let added = json(isolated_gosh(&config).args(["--output", "json", "add", path]));
    assert_eq!(added[0]["existing"], true);
    assert!(saved(&config)[0]["id"].is_string());
}

#[test]
#[cfg(unix)]
fn a_terminated_download_is_saved() {
    let Ranged { server, served, .. } = ranged();
    let dir = tempfile::tempdir().unwrap();
    let config = temp_config(&dir);
    let url = format!("{}/file.bin", server.url);
    let enough = || served.load(Ordering::Relaxed) > 300_000;
    assert_eq!(run_until(&config, &[&url], "-TERM", enough), Some(143));
    let list = saved(&config);
    assert_eq!(list[0]["state"]["state"], "paused");
    assert!(list[0]["progress"]["completed_size"].as_u64().unwrap() > 0);
}
