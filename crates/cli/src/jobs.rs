// SPDX-License-Identifier: GPL-2.0-only
//! Detached background command runner for macOS (`beringia run --detach -- <CMD...>` and `beringia jobs`, v0.6.0).
//!
//! Spawns a detached guest command via `beringia exec -- <CMD...>`, records its metadata in
//! `$BERINGIA_WORK/jobs/<id>.json`, and streams output to `$BERINGIA_WORK/jobs/<id>.log` so long-running builds
//! (`xcodebuild`, `cargo build`, `brew install`) survive terminal closure and can be inspected or stopped anytime.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobRecord {
    pub id: String,
    pub pid: u32,
    pub instance: u32,
    pub command: Vec<String>,
    pub started_unix: u64,
    pub log_path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct JobStatus {
    pub id: String,
    pub pid: u32,
    pub instance: u32,
    pub running: bool,
    pub command: Vec<String>,
    pub started_unix: u64,
    pub log_path: String,
}

pub fn jobs_dir(work: &Path) -> PathBuf {
    work.join("jobs")
}

fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: kill(pid, 0) only probes whether the process exists.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

/// Spawn a detached background job executing `cmd` inside macOS `instance`.
pub fn spawn_detached(work: &Path, instance: u32, cmd: &[String]) -> Result<JobRecord, String> {
    if cmd.is_empty() {
        return Err("missing command after --".into());
    }
    let dir = jobs_dir(work);
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let id = format!("job-{}-{:03}", now.as_secs(), now.subsec_millis());
    let log_path = dir.join(format!("{id}.log"));
    let out = File::create(&log_path).map_err(|e| format!("{}: {e}", log_path.display()))?;
    let err = out.try_clone().map_err(|e| format!("{}: {e}", log_path.display()))?;

    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("beringia"));
    let mut proc = Command::new(exe);
    proc.args(["-i", &instance.to_string(), "exec", "-n", "--"])
        .args(cmd)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err));
    // Detach into its own session so closing the caller's terminal does not send SIGHUP.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid() is async-signal-safe and takes no pointers.
        unsafe {
            proc.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    let child = proc.spawn().map_err(|e| format!("spawn detached job: {e}"))?;
    let rec = JobRecord {
        id: id.clone(),
        pid: child.id(),
        instance,
        command: cmd.to_vec(),
        started_unix: now.as_secs(),
        log_path: log_path.display().to_string(),
    };
    let meta = dir.join(format!("{id}.json"));
    let body = serde_json::to_string_pretty(&rec).map_err(|e| e.to_string())?;
    fs::write(&meta, body).map_err(|e| format!("{}: {e}", meta.display()))?;
    Ok(rec)
}

/// List recorded detached jobs with live running/exited status.
pub fn list_jobs(work: &Path) -> Vec<JobStatus> {
    let dir = jobs_dir(work);
    let Ok(rd) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for ent in rd.flatten() {
        let p = ent.path();
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&p) else { continue };
        let Ok(rec) = serde_json::from_str::<JobRecord>(&raw) else {
            continue;
        };
        out.push(JobStatus {
            running: pid_alive(rec.pid),
            id: rec.id,
            pid: rec.pid,
            instance: rec.instance,
            command: rec.command,
            started_unix: rec.started_unix,
            log_path: rec.log_path,
        });
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.started_unix));
    out
}

/// Read the log file of a detached job.
pub fn read_job_log(work: &Path, id: &str) -> Result<String, String> {
    let p = jobs_dir(work).join(format!("{id}.log"));
    fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))
}

/// Send SIGTERM to a running detached job.
pub fn kill_job(work: &Path, id: &str) -> Result<(), String> {
    let p = jobs_dir(work).join(format!("{id}.json"));
    let raw = fs::read_to_string(&p).map_err(|e| format!("unknown job {id}: {e}"))?;
    let rec: JobRecord = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    if !pid_alive(rec.pid) {
        return Ok(());
    }
    // SAFETY: sends SIGTERM to the recorded detached job process group.
    let rc = unsafe { libc::kill(rec.pid as libc::pid_t, libc::SIGTERM) };
    if rc == 0 {
        Ok(())
    } else {
        Err(format!("kill {}: {}", rec.pid, std::io::Error::last_os_error()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_and_reads_detached_job_records() {
        let dir = std::env::temp_dir().join(format!("beringia-jobs-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let jdir = jobs_dir(&dir);
        fs::create_dir_all(&jdir).unwrap();
        let rec = JobRecord {
            id: "job-1000-001".into(),
            pid: std::process::id(),
            instance: 0,
            command: vec!["xcodebuild".into(), "test".into()],
            started_unix: 1000,
            log_path: jdir.join("job-1000-001.log").display().to_string(),
        };
        fs::write(
            jdir.join("job-1000-001.json"),
            serde_json::to_string_pretty(&rec).unwrap(),
        )
        .unwrap();
        fs::write(jdir.join("job-1000-001.log"), "Build succeeded\n").unwrap();

        let jobs = list_jobs(&dir);
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].id, "job-1000-001");
        assert!(jobs[0].running);
        assert_eq!(read_job_log(&dir, "job-1000-001").unwrap(), "Build succeeded\n");
        let _ = fs::remove_dir_all(&dir);
    }
}
