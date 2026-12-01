//! The drive tools from the browser: back a drive up, clone it, format it,
//! check its capacity.
//!
//! | Route | Does |
//! |---|---|
//! | `POST /api/tool` `{ "request": …, "confirm": … }` | start (needs the flash guards) |
//! | `GET /api/tool` | status |
//! | `POST /api/tool/cancel` | stop (needs the flash guards) |
//!
//! A tool erases drives like a flash does, so it passes the same guards
//! (loopback, `Host`, token), and:
//!
//! - every drive in the request is matched against a fresh detection **on
//!   the server** and checked with `drive_tools::authorize`;
//! - a request that erases a drive must name that drive again in `confirm`
//!   — what the user saw and accepted in the dialog;
//! - one tool at a time, and never while a flash runs (nor a flash while a
//!   tool runs).

use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};

use flashkraft_core::domain::DriveInfo;
use flashkraft_core::drive_tools::{self, ToolRequest, ToolState, ToolUpdate};
use serde::{Deserialize, Serialize};

use crate::flash::Reject;

/// Body of `POST /api/tool`.
#[derive(Debug, Clone, Deserialize)]
pub struct StartRequest {
    pub request: ToolRequest,
    /// The device whose content the user agreed to lose; must be the one
    /// the request erases.
    #[serde(default)]
    pub confirm: Option<String>,
}

fn reject(status: u16, message: impl Into<String>) -> Reject {
    Reject {
        status,
        message: message.into(),
    }
}

/// The checks on the request itself, against freshly detected `drives`.
pub fn validate(body: &StartRequest, drives: &[DriveInfo]) -> Result<(), Reject> {
    if let ToolRequest::Backup { dest, .. } = &body.request
        && !dest.is_absolute()
    {
        return Err(reject(400, "give the image file with its full path"));
    }
    drive_tools::authorize(&body.request, drives).map_err(|e| reject(400, e))?;
    if let Some(erased) = body.request.erases()
        && body.confirm.as_deref() != Some(erased)
    {
        return Err(reject(
            400,
            format!("confirm must name the drive that is erased ({erased})"),
        ));
    }
    Ok(())
}

#[derive(Debug)]
struct Job {
    request: ToolRequest,
    state: ToolState,
    cancel: Arc<AtomicBool>,
}

/// What `GET /api/tool` returns.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct ToolStatus {
    /// A tool was started since the server came up.
    pub present: bool,
    pub running: bool,
    pub name: String,
    /// What the tool does, as the dialog said it.
    pub description: String,
    pub stage: String,
    pub message: String,
    pub fraction: f32,
    pub speed_mb_s: f32,
    /// What the tool made or found.
    pub summary: Option<String>,
    pub error: Option<String>,
}

/// Holds the one tool the server runs at a time.
#[derive(Debug, Default)]
pub struct Manager {
    job: Mutex<Option<Job>>,
}

static MANAGER: OnceLock<Manager> = OnceLock::new();

/// The process-wide tool manager.
pub fn manager() -> &'static Manager {
    MANAGER.get_or_init(Manager::default)
}

impl Manager {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Job>> {
        self.job.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn is_running(&self) -> bool {
        self.lock().as_ref().is_some_and(|j| j.state.is_running())
    }

    /// Start `request`. Refused while another tool runs. (That no flash
    /// runs is the caller's check: see `api::tool_start`.)
    pub fn start(&'static self, request: ToolRequest) -> Result<(), Reject> {
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut job = self.lock();
            if job.as_ref().is_some_and(|j| j.state.is_running()) {
                return Err(reject(409, "a drive tool is already running"));
            }
            *job = Some(Job {
                state: ToolState::new(&request),
                request: request.clone(),
                cancel: cancel.clone(),
            });
        }
        let updates = drive_tools::spawn_tool(request, cancel);
        let spawned = std::thread::Builder::new()
            .name("flashkraft-web-tool".into())
            .spawn(move || {
                for update in updates {
                    self.apply(&update);
                }
                // A stream that ends without a verdict must not leave the
                // job "running" for ever.
                self.apply(&ToolUpdate::Failed(
                    "the tool ended unexpectedly".to_string(),
                ));
            });
        if let Err(e) = spawned {
            let reason = format!("could not start the tool thread: {e}");
            if let Some(job) = self.lock().as_ref() {
                job.cancel.store(true, Ordering::SeqCst);
            }
            self.apply(&ToolUpdate::Failed(reason.clone()));
            return Err(reject(500, reason));
        }
        Ok(())
    }

    /// Fold an update in; anything after the verdict is ignored.
    fn apply(&self, update: &ToolUpdate) {
        if let Some(job) = self.lock().as_mut()
            && job.state.is_running()
        {
            job.state.apply(update);
        }
    }

    /// Ask the running tool to stop. Returns whether there was one.
    pub fn cancel(&self) -> bool {
        match self.lock().as_ref() {
            Some(job) if job.state.is_running() => {
                job.cancel.store(true, Ordering::SeqCst);
                true
            }
            _ => false,
        }
    }

    pub fn status(&self) -> ToolStatus {
        let job = self.lock();
        let Some(job) = job.as_ref() else {
            return ToolStatus::default();
        };
        let (summary, error) = match &job.state.verdict {
            Some(Ok(summary)) => (Some(summary.clone()), None),
            Some(Err(error)) => (None, Some(error.clone())),
            None => (None, None),
        };
        ToolStatus {
            present: true,
            running: job.state.is_running(),
            name: job.state.name.clone(),
            description: job.request.describe(),
            stage: job.state.stage.clone(),
            message: job.state.message.clone(),
            fraction: job.state.fraction,
            speed_mb_s: job.state.speed_mb_s,
            summary,
            error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usb(path: &str, size_gb: f64) -> DriveInfo {
        DriveInfo::new(format!("Stick {path}"), path.into(), size_gb, path.into())
    }

    fn drives() -> Vec<DriveInfo> {
        let mut system = usb("/dev/sda", 500.0);
        system.is_system = true;
        vec![system, usb("/dev/sdb", 32.0), usb("/dev/sdc", 16.0)]
    }

    fn body(request: ToolRequest, confirm: Option<&str>) -> StartRequest {
        StartRequest {
            request,
            confirm: confirm.map(str::to_string),
        }
    }

    fn format(device: &str) -> ToolRequest {
        ToolRequest::Format {
            device: device.into(),
            label: "x".into(),
        }
    }

    #[test]
    fn an_erasing_request_must_name_its_drive_again() {
        let drives = drives();
        assert!(validate(&body(format("/dev/sdb"), Some("/dev/sdb")), &drives).is_ok());
        for confirm in [None, Some("/dev/sdc"), Some("yes"), Some("")] {
            let err = validate(&body(format("/dev/sdb"), confirm), &drives).unwrap_err();
            assert_eq!(err.status, 400, "{confirm:?}");
            assert!(err.message.contains("/dev/sdb"), "{}", err.message);
        }
        // A clone erases its target, not its source.
        let clone = ToolRequest::Clone {
            source: "/dev/sdc".into(),
            target: "/dev/sdb".into(),
        };
        assert!(validate(&body(clone.clone(), Some("/dev/sdb")), &drives).is_ok());
        assert!(validate(&body(clone, Some("/dev/sdc")), &drives).is_err());
    }

    #[test]
    fn a_backup_needs_a_full_path_and_no_confirmation() {
        let drives = drives();
        let backup = |dest: &std::path::Path| ToolRequest::Backup {
            device: "/dev/sdb".into(),
            dest: dest.into(),
            overwrite: false,
        };
        // A full path, whatever that looks like on this platform.
        let dir = tempfile::tempdir().unwrap();
        assert!(validate(&body(backup(&dir.path().join("a.img")), None), &drives).is_ok());
        let err = validate(&body(backup("a.img".as_ref()), None), &drives).unwrap_err();
        assert!(err.message.contains("full path"));
    }

    #[test]
    fn the_servers_own_drive_list_decides() {
        let drives = drives();
        for device in ["/dev/sda", "/dev/sdz", "/etc/passwd"] {
            let err = validate(&body(format(device), Some(device)), &drives).unwrap_err();
            assert_eq!(err.status, 400, "{device}");
        }
    }

    #[test]
    fn the_request_body_is_what_the_page_sends() {
        let json =
            r#"{"request":{"Check":{"device":"/dev/sdb","full":false}},"confirm":"/dev/sdb"}"#;
        let parsed: StartRequest = serde_json::from_str(json).unwrap();
        assert_eq!(
            parsed.request,
            ToolRequest::Check {
                device: "/dev/sdb".into(),
                full: false
            }
        );
        assert_eq!(parsed.confirm.as_deref(), Some("/dev/sdb"));
        // `confirm` may be left out (a backup).
        let json =
            r#"{"request":{"Backup":{"device":"/dev/sdb","dest":"/a.img","overwrite":false}}}"#;
        assert!(
            serde_json::from_str::<StartRequest>(json)
                .unwrap()
                .confirm
                .is_none()
        );
    }

    fn wait_until_finished(m: &Manager) -> ToolStatus {
        for _ in 0..1000 {
            let status = m.status();
            if status.present && !status.running {
                return status;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the tool never finished: {:?}", m.status());
    }

    /// A real backup of a file standing in for a drive, through the manager.
    #[test]
    fn a_tool_runs_to_its_verdict_and_frees_the_slot() {
        let dir = tempfile::tempdir().unwrap();
        let drive = dir.path().join("drive.bin");
        std::fs::write(&drive, vec![7u8; 200_000]).unwrap();
        let m: &'static Manager = Box::leak(Box::default());
        assert_eq!(m.status(), ToolStatus::default());
        assert!(!m.cancel());

        let backup = |name: &str| ToolRequest::Backup {
            device: drive.display().to_string(),
            dest: dir.path().join(name),
            overwrite: false,
        };
        m.start(backup("a.img")).unwrap();
        let done = wait_until_finished(m);
        assert_eq!(done.name, "Backup");
        assert!(done.description.contains("a.img"));
        assert!(
            done.summary.as_ref().unwrap().contains("SHA-256"),
            "{done:?}"
        );
        assert_eq!((done.error, done.fraction), (None, 1.0));
        assert!(!m.is_running());

        // The slot is free; a failure is reported as one.
        m.start(backup("a.img")).unwrap();
        let failed = wait_until_finished(m);
        assert!(failed.error.as_ref().unwrap().contains("already exists"));
        assert!(failed.summary.is_none());
    }

    #[test]
    fn updates_after_the_verdict_change_nothing() {
        let m: &'static Manager = Box::leak(Box::default());
        *m.lock() = Some(Job {
            request: format("/dev/sdb"),
            state: ToolState::new(&format("/dev/sdb")),
            cancel: Arc::default(),
        });
        assert!(m.is_running());
        assert!(m.cancel(), "a running tool can be stopped");
        m.apply(&ToolUpdate::Done("made".into()));
        m.apply(&ToolUpdate::Failed("the tool ended unexpectedly".into()));
        assert_eq!(m.status().summary.as_deref(), Some("made"));
        assert_eq!(m.status().error, None);
        assert_eq!(
            m.start(format("/dev/sdb")).map_err(|e| e.status),
            Ok(()),
            "the slot is free"
        );
    }
}
