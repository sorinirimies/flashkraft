//! A whole flash through the real binary and its HTTP API, in demo mode:
//! nothing is written to any device, but everything else is the code a real
//! flash runs — command line, guards, validation against the (demo) drive
//! list, the job manager, progress, history and cancel.
//!
//! The server is a child process with its own settings directory, so the
//! test neither sees nor changes the developer's history.

use std::{
    io::{Read, Write},
    net::TcpStream,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// One HTTP/1.1 request → (status, body).
fn http(
    port: u16,
    method: &str,
    target: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect to the test server");
    s.set_read_timeout(Some(Duration::from_secs(10)))
        .expect("set a read timeout");
    let mut req =
        format!("{method} {target} HTTP/1.1\r\nConnection: close\r\nHost: 127.0.0.1:{port}\r\n");
    for (k, v) in headers {
        req += &format!("{k}: {v}\r\n");
    }
    req += &format!("Content-Length: {}\r\n\r\n{body}", body.len());
    s.write_all(req.as_bytes()).expect("send the request");
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let status = out
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let body = out.split_once("\r\n\r\n").map_or("", |(_, b)| b);
    (status, body.to_string())
}

/// A port nothing listens on, and that no other test of this binary was
/// given: the tests run in parallel, and a port found free by binding and
/// releasing it can be found "free" by the next test too.
fn free_port() -> u16 {
    static HANDED_OUT: std::sync::Mutex<Vec<u16>> = std::sync::Mutex::new(Vec::new());
    let mut handed_out = HANDED_OUT.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .expect("find a free port")
            .port();
        if !handed_out.contains(&port) {
            handed_out.push(port);
            return port;
        }
    }
}

/// The server process; killed when the test ends, however it ends.
struct Server {
    child: Child,
    port: u16,
    _config: tempfile::TempDir,
    config_path: std::path::PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    /// Start `flashkraft-web --demo` on a free port. `step_ms` is the pace
    /// of the simulated flash.
    fn start(step_ms: &str, extra: &[&str]) -> Self {
        // A port that was free a moment ago can be taken by the time the
        // server binds it (anything on the machine may ask for one). Then the
        // server exits at once: try again with another port.
        let mut last = String::new();
        for _ in 0..10 {
            match Self::try_start(step_ms, extra) {
                Ok(server) => return server,
                Err(why) => last = why,
            }
        }
        panic!("flashkraft-web could not be started: {last}");
    }

    fn try_start(step_ms: &str, extra: &[&str]) -> Result<Self, String> {
        let port = free_port();
        let config = tempfile::tempdir().expect("settings directory");
        let child = Command::new(env!("CARGO_BIN_EXE_flashkraft-web"))
            .args(["--demo", "--no-open", "--port", &port.to_string()])
            .args(extra)
            .env("FLASHKRAFT_CONFIG_DIR", config.path())
            .env("FLASHKRAFT_DOWNLOAD_DIR", config.path().join("downloads"))
            .env("FLASHKRAFT_DEMO_STEP_MS", step_ms)
            .env_remove("FLASHKRAFT_WEB_ASSETS")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start flashkraft-web");
        // From here on `Drop` kills the child, whichever way this returns.
        let mut server = Self {
            child,
            port,
            config_path: config.path().to_path_buf(),
            _config: config,
        };
        let deadline = Instant::now() + Duration::from_secs(30);
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            server.exited()?;
            if Instant::now() >= deadline {
                return Err("the server did not come up".to_string());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // Something answers on the port — make sure it is our server, not
        // one that was there already while ours failed to bind.
        std::thread::sleep(Duration::from_millis(100));
        server.exited()?;
        Ok(server)
    }

    /// `Err` when the server process is gone.
    fn exited(&mut self) -> Result<(), String> {
        match self.child.try_wait() {
            Ok(None) => Ok(()),
            Ok(Some(status)) => Err(format!(
                "it exited at once ({status}); port {} was probably taken",
                self.port
            )),
            Err(e) => Err(format!("cannot ask after the server: {e}")),
        }
    }

    fn get(&self, target: &str) -> (u16, String) {
        http(self.port, "GET", target, &[], "")
    }

    /// The per-process token, read from the page the server itself serves.
    fn token(&self) -> String {
        let (status, page) = self.get("/");
        assert_eq!(status, 200);
        let marker = "name=\"flashkraft-token\" content=\"";
        let start = page.find(marker).expect("the page carries the token") + marker.len();
        page[start..]
            .split('"')
            .next()
            .expect("token value")
            .to_string()
    }

    fn post(&self, target: &str, token: &str, body: &str) -> (u16, String) {
        http(
            self.port,
            "POST",
            target,
            &[
                ("content-type", "application/json"),
                ("x-flashkraft-token", token),
            ],
            body,
        )
    }

    fn status(&self) -> serde_json::Value {
        let (status, body) = self.get("/api/flash");
        assert_eq!(status, 200);
        serde_json::from_str(&body).expect("flash status is JSON")
    }

    /// Poll until the job is no longer running; returns the final status.
    fn wait_until_finished(&self) -> serde_json::Value {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let status = self.status();
            if status["present"] == true && status["running"] == false {
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "the flash never finished: {status}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn image(dir: &std::path::Path, name: &str, content: &[u8]) -> String {
    let path = dir.join(name);
    std::fs::write(&path, content).expect("write the test image");
    path.display().to_string()
}

fn start_request(image: &str, devices: &[&str], confirm: usize) -> String {
    serde_json::json!({ "image": image, "devices": devices, "confirm": confirm }).to_string()
}

#[test]
fn two_drives_are_flashed_and_recorded() {
    let server = Server::start("1", &[]);
    let token = server.token();
    let dir = tempfile::tempdir().unwrap();
    let img = image(dir.path(), "os.img", &[7u8; 64 * 1024]);

    let (status, body) = server.post(
        "/api/flash",
        &token,
        &start_request(&img, &["/dev/sdb", "/dev/sdc"], 2),
    );
    assert_eq!(status, 200, "{body}");

    let done = server.wait_until_finished();
    assert_eq!(done["done"], 2, "{done}");
    assert_eq!(done["failed"], 0);
    assert_eq!(done["progress"], 1.0);
    let targets = done["targets"].as_array().unwrap();
    assert!(
        targets
            .iter()
            .all(|t| t["status"] == "done" && t["progress"] == 1.0)
    );

    // Both drives are in the history — in this run's own settings directory.
    let (_, history) = server.get("/api/history");
    let history: serde_json::Value = serde_json::from_str(&history).unwrap();
    assert_eq!(history.as_array().unwrap().len(), 2, "{history}");
    assert!(history[0]["image_name"] == "os.img");
    assert!(server.config_path.join("web-settings.json").is_file());

    // A finished job does not block the next one.
    let (status, _) = server.post("/api/flash", &token, &start_request(&img, &["/dev/sdb"], 1));
    assert_eq!(status, 200);
    server.wait_until_finished();
}

#[test]
fn a_running_flash_blocks_a_second_one_and_can_be_cancelled() {
    // Slow enough that the flash is certainly still running when we act.
    let server = Server::start("200", &[]);
    let token = server.token();
    let dir = tempfile::tempdir().unwrap();
    let img = image(dir.path(), "os.img", &[7u8; 4096]);
    let request = start_request(&img, &["/dev/sdb"], 1);

    assert_eq!(server.post("/api/flash", &token, &request).0, 200);
    assert_eq!(server.status()["running"], true);

    let (status, body) = server.post("/api/flash", &token, &request);
    assert_eq!(status, 409, "{body}");

    assert_eq!(server.post("/api/flash/cancel", &token, "{}").0, 200);
    let done = server.wait_until_finished();
    assert_eq!(done["failed"], 1, "{done}");
    assert!(
        done["targets"][0]["error"]
            .as_str()
            .unwrap()
            .contains("cancelled")
    );
    // Nothing was flashed, so nothing is recorded.
    let (_, history) = server.get("/api/history");
    assert_eq!(history.trim(), "[]");
}

#[test]
fn requests_that_must_not_start_a_flash() {
    let server = Server::start("1", &[]);
    let token = server.token();
    let dir = tempfile::tempdir().unwrap();
    let img = image(dir.path(), "os.img", &[7u8; 4096]);
    let packed = image(dir.path(), "vm.qcow2", b"QFI\xfb\0\0\0\x03");

    let refused = |body: String| {
        let (status, text) = server.post("/api/flash", &token, &body);
        assert_eq!(status, 400, "{text}");
        text
    };
    // the system disk of the demo set
    assert!(refused(start_request(&img, &["/dev/nvme0n1"], 1)).contains("/dev/nvme0n1"));
    // a path that is no drive at all
    assert!(refused(start_request(&img, &["/etc/passwd"], 1)).contains("not a detected drive"));
    // a virtual disk
    assert!(refused(start_request(&packed, &["/dev/sdb"], 1)).contains("qcow2"));
    // the count the user confirmed is not the count selected
    assert!(refused(start_request(&img, &["/dev/sdb", "/dev/sdc"], 1)).contains("confirm"));
    // a missing image
    refused(start_request("/nonexistent/os.img", &["/dev/sdb"], 1));

    // without the token, whatever the body
    let (status, _) = http(
        server.port,
        "POST",
        "/api/flash",
        &[("content-type", "application/json")],
        &start_request(&img, &["/dev/sdb"], 1),
    );
    assert_eq!(status, 403);

    assert_eq!(server.status()["present"], false, "no job was created");
}

#[test]
fn a_read_only_server_never_flashes() {
    let server = Server::start("1", &["--read-only"]);
    let token = server.token();
    let dir = tempfile::tempdir().unwrap();
    let img = image(dir.path(), "os.img", &[7u8; 4096]);

    let (status, body) = server.post("/api/flash", &token, &start_request(&img, &["/dev/sdb"], 1));
    assert_eq!(status, 403, "{body}");
    assert_eq!(server.status()["present"], false);
    // It still lists the drives.
    let (status, drives) = server.get("/api/drives");
    assert_eq!(status, 200);
    assert!(drives.contains("/dev/sdb"));
}

#[test]
fn the_binary_lists_its_themes() {
    let out = Command::new(env!("CARGO_BIN_EXE_flashkraft-web"))
        .arg("--list-themes")
        .output()
        .expect("run flashkraft-web");
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).lines().count(),
        flashkraft_core::THEME_COUNT
    );
}

/// Serves `body` at any path, once per connection, on a free port.
fn serve_file(body: Vec<u8>) -> u16 {
    // Bound here and kept: this port cannot be given to anyone else.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("address").port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut request = [0u8; 2048];
            let n = stream.read(&mut request).unwrap_or(0);
            let head_only = request[..n].starts_with(b"HEAD");
            let wanted = String::from_utf8_lossy(&request[..n]).contains(" /os.img ");
            let (status, payload): (&str, &[u8]) = if wanted {
                ("200 OK", &body)
            } else {
                ("404 Not Found", b"")
            };
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                )
                .as_bytes(),
            );
            if !head_only {
                let _ = stream.write_all(payload);
            }
        }
    });
    port
}

/// The whole "flash from a URL" path: the server downloads the image, and
/// the file it reports is flashed.
#[test]
fn an_image_is_downloaded_from_a_url_and_then_flashed() {
    let server = Server::start("1", &[]);
    let token = server.token();
    let image = vec![7u8; 300_000];
    let origin = serve_file(image.clone());
    let url = format!("http://127.0.0.1:{origin}/os.img");

    // Nothing yet; and the guards are those of flashing.
    let (_, body) = server.get("/api/download");
    assert!(body.contains("\"present\":false"), "{body}");
    let (status, _) = http(
        server.port,
        "POST",
        "/api/download",
        &[("content-type", "application/json")],
        &serde_json::json!({ "url": url }).to_string(),
    );
    assert_eq!(status, 403, "no token, no download");
    let (status, body) = server.post(
        "/api/download",
        &token,
        &serde_json::json!({ "url": "file:///etc/passwd" }).to_string(),
    );
    assert_eq!(status, 400, "{body}");

    let (status, body) = server.post(
        "/api/download",
        &token,
        &serde_json::json!({ "url": url }).to_string(),
    );
    assert_eq!(status, 200, "{body}");

    let deadline = Instant::now() + Duration::from_secs(60);
    let done = loop {
        let (_, body) = server.get("/api/download");
        let status: serde_json::Value = serde_json::from_str(&body).expect("status is JSON");
        if status["present"] == true && status["running"] == false {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "the download never finished: {status}"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(done["error"], serde_json::Value::Null, "{done}");
    let path = done["path"]
        .as_str()
        .expect("a finished download has a path");
    assert!(
        std::path::Path::new(path).ends_with(std::path::Path::new("downloads").join("os.img")),
        "{path}"
    );
    assert!(std::fs::read(path).expect("the downloaded file") == image);

    // The downloaded file is an image like any other.
    let (status, body) = server.post("/api/flash", &token, &start_request(path, &["/dev/sdb"], 1));
    assert_eq!(status, 200, "{body}");
    assert_eq!(server.wait_until_finished()["done"], 1);

    // Nothing to stop any more; the route still answers.
    assert_eq!(server.post("/api/download/cancel", &token, "{}").0, 200);
}

fn tool_request(request: serde_json::Value, confirm: Option<&str>) -> String {
    serde_json::json!({ "request": request, "confirm": confirm }).to_string()
}

fn wait_for_tool(server: &Server) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let (_, body) = server.get("/api/tool");
        let status: serde_json::Value = serde_json::from_str(&body).expect("tool status is JSON");
        if status["present"] == true && status["running"] == false {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "the tool never finished: {status}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The drive tools over HTTP, in demo mode (simulated; no drive is touched).
#[test]
fn a_drive_tool_runs_only_when_guarded_checked_and_confirmed() {
    let server = Server::start("1", &[]);
    let token = server.token();
    let format = serde_json::json!({ "Format": { "device": "/dev/sdb", "label": "data" } });

    let (_, body) = server.get("/api/tool");
    assert!(body.contains("\"present\":false"), "{body}");

    // No token: nothing, whatever the body says.
    let (status, _) = http(
        server.port,
        "POST",
        "/api/tool",
        &[("content-type", "application/json")],
        &tool_request(format.clone(), Some("/dev/sdb")),
    );
    assert_eq!(status, 403);

    let refused = |body: String, reason: &str| {
        let (status, text) = server.post("/api/tool", &token, &body);
        assert_eq!(status, 400, "{text}");
        assert!(text.contains(reason), "{text}");
    };
    // The drive that is erased must be named again…
    refused(tool_request(format.clone(), None), "confirm");
    refused(tool_request(format.clone(), Some("/dev/sdc")), "confirm");
    // …and must be one the server itself detects and may erase.
    let system = serde_json::json!({ "Check": { "device": "/dev/nvme0n1", "full": false } });
    refused(tool_request(system, Some("/dev/nvme0n1")), "system drive");
    let file = serde_json::json!({ "Format": { "device": "/etc/passwd", "label": "x" } });
    refused(
        tool_request(file, Some("/etc/passwd")),
        "not a detected drive",
    );
    let relative = serde_json::json!({ "Backup": { "device": "/dev/sdb", "dest": "a.img", "overwrite": false } });
    refused(tool_request(relative, None), "full path");
    assert!(
        server.get("/api/tool").1.contains("\"present\":false"),
        "nothing started"
    );

    let (status, body) = server.post("/api/tool", &token, &tool_request(format, Some("/dev/sdb")));
    assert_eq!(status, 200, "{body}");
    let done = wait_for_tool(&server);
    assert_eq!(done["name"], "Format");
    assert_eq!(done["error"], serde_json::Value::Null, "{done}");
    assert!(
        done["summary"]
            .as_str()
            .unwrap()
            .contains("no drive was touched"),
        "{done}"
    );
    assert!(
        done["description"].as_str().unwrap().contains("\"DATA\""),
        "{done}"
    );
}

#[test]
fn a_tool_and_a_flash_do_not_run_at_the_same_time() {
    let server = Server::start("100", &[]);
    let token = server.token();
    let dir = tempfile::tempdir().unwrap();
    let img = image(dir.path(), "os.img", &[7u8; 4096]);
    let check = serde_json::json!({ "Check": { "device": "/dev/sdb", "full": false } });

    assert_eq!(
        server
            .post(
                "/api/tool",
                &token,
                &tool_request(check.clone(), Some("/dev/sdb"))
            )
            .0,
        200
    );
    // While the tool runs: no second tool, no flash.
    let (status, body) = server.post(
        "/api/tool",
        &token,
        &tool_request(check.clone(), Some("/dev/sdb")),
    );
    assert_eq!(status, 409, "{body}");
    let (status, body) = server.post("/api/flash", &token, &start_request(&img, &["/dev/sdc"], 1));
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("drive tool"), "{body}");

    // Stop it; the verdict says so.
    assert_eq!(server.post("/api/tool/cancel", &token, "{}").0, 200);
    let stopped = wait_for_tool(&server);
    assert_eq!(stopped["error"], "Cancelled", "{stopped}");

    // And the other way round: no tool while a flash runs.
    assert_eq!(
        server
            .post("/api/flash", &token, &start_request(&img, &["/dev/sdc"], 1))
            .0,
        200
    );
    let (status, body) = server.post("/api/tool", &token, &tool_request(check, Some("/dev/sdb")));
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("flash is running"), "{body}");
    assert_eq!(server.post("/api/flash/cancel", &token, "{}").0, 200);
    server.wait_until_finished();
}

/// Demo mode switched on through the environment (not `--demo`) must not
/// ask for root either: the screenshot scripts and CI use `FLASHKRAFT_DEMO=1`.
/// A stand-in `sudo` and `pkexec` on the PATH record being asked.
#[cfg(unix)]
#[test]
fn demo_mode_from_the_environment_never_asks_for_root() {
    use std::os::unix::fs::PermissionsExt;
    let bin = tempfile::tempdir().unwrap();
    let asked = bin.path().join("asked");
    for tool in ["sudo", "pkexec"] {
        let script = bin.path().join(tool);
        std::fs::write(
            &script,
            format!("#!/bin/sh\necho {tool} >> {}\nexit 1\n", asked.display()),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let config = tempfile::tempdir().unwrap();
    let port = free_port();
    let mut child = Command::new(env!("CARGO_BIN_EXE_flashkraft-web"))
        .args(["--no-open", "--port", &port.to_string()])
        .env("FLASHKRAFT_DEMO", "1")
        .env("FLASHKRAFT_CONFIG_DIR", config.path())
        .env(
            "PATH",
            format!(
                "{}:{}",
                bin.path().display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .env_remove("FLASHKRAFT_ESCALATED")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start flashkraft-web");
    let deadline = Instant::now() + Duration::from_secs(30);
    let up = loop {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break true;
        }
        if child.try_wait().expect("ask after the server").is_some() || Instant::now() > deadline {
            break false;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let _ = child.kill();
    let _ = child.wait();
    assert!(up, "the server did not come up");
    assert!(
        !asked.exists(),
        "root was asked for: {:?}",
        std::fs::read_to_string(&asked)
    );
}
