// SPDX-License-Identifier: GPL-2.0-only
//! What the installer downloads (G5): Apple's full update package and the KDK, from where the manifest says, into
//! beringia-ui.exe's download folder. Windows' own curl.exe (System32 since Windows 10 1803) fetches, resuming from what is
//! there (`-C -`), so a pause is the process ended and a restart goes on; progress is the file's size against the
//! manifest's. A finished file is checked by size and digest before anything uses it. The files come from Apple and
//! its mirror on the user's machine: Beringia distributes none of them.
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// One file to fetch (manifest.rs).
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// what the page calls it
    pub name: String,
    pub url: String,
    pub size: u64,
    /// "sha1:<hex>" or "sha256:<hex>"
    pub digest: String,
    /// the file's name in the download folder
    pub file: String,
    /// the HTTP User-Agent the source wants ("" for curl's own)
    pub agent: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// not started, nothing on disk
    Idle,
    Running {
        done: u64,
        total: u64,
    },
    Paused {
        done: u64,
        total: u64,
    },
    /// the file is whole and its digest is the manifest's
    Done,
    Failed(String),
}

/// The curl command line that fetches `item` into `to`, going on from what `to` holds.
pub fn curl_args(item: &Item, to: &Path) -> Vec<String> {
    let mut a: Vec<String> = [
        "--location",
        "--fail",
        "--silent",
        "--show-error",
        "--retry",
        "5",
        "--retry-delay",
        "5",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if !item.agent.is_empty() {
        a.push("--user-agent".into());
        a.push(item.agent.clone());
    }
    a.extend(["--continue-at".into(), "-".into(), "--output".into()]);
    a.push(to.to_string_lossy().into_owned());
    a.push(item.url.clone());
    a
}

/// The file's digest in the manifest's form ("sha1:<hex>" or "sha256:<hex>", by `kind`); `progress` gets the bytes read.
pub fn digest(path: &Path, kind: &str, progress: &mut dyn FnMut(u64)) -> std::io::Result<String> {
    use sha1::Digest as _;
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut buf = vec![0u8; 1 << 20];
    let mut s1 = sha1::Sha1::new();
    let mut s2 = sha2::Sha256::new();
    let mut read = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if kind == "sha1" {
            s1.update(&buf[..n]);
        } else {
            s2.update(&buf[..n]);
        }
        read += n as u64;
        progress(read);
    }
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    Ok(if kind == "sha1" {
        format!("sha1:{}", hex(&s1.finalize()))
    } else {
        format!("sha256:{}", hex(&s2.finalize()))
    })
}

/// Whether the file at `path` is `item`: its size, then its digest.
pub fn verify(item: &Item, path: &Path, progress: &mut dyn FnMut(u64)) -> Result<(), String> {
    let len = std::fs::metadata(path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .len();
    if len != item.size {
        return Err(format!("{}: {len} bytes, not {}", item.name, item.size));
    }
    let kind = item.digest.split(':').next().unwrap_or("");
    let got = digest(path, kind, progress).map_err(|e| format!("{}: {e}", path.display()))?;
    if !got.eq_ignore_ascii_case(&item.digest) {
        return Err(format!("{}: digest {got}, not {}", item.name, item.digest));
    }
    Ok(())
}

/// One item's fetch: started, paused (the process ended), its progress, its end.
pub struct Fetch {
    pub item: Item,
    pub path: PathBuf,
    /// "curl.exe" on Windows, "curl" elsewhere (tests)
    curl: String,
    child: Option<Child>,
    verified: bool,
}

impl Fetch {
    pub fn new(item: Item, dir: &Path) -> Fetch {
        let path = dir.join(&item.file);
        Fetch {
            item,
            path,
            curl: if cfg!(windows) { "curl.exe" } else { "curl" }.into(),
            child: None,
            verified: false,
        }
    }

    fn have(&self) -> u64 {
        std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0)
    }

    /// Start, or go on from where it stopped.
    pub fn start(&mut self) -> Result<(), String> {
        if self.child.is_some() || self.verified {
            return Ok(());
        }
        if let Some(d) = self.path.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let mut c = Command::new(&self.curl);
        c.args(curl_args(&self.item, &self.path))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        self.child = Some(c.spawn().map_err(|e| format!("{}: {e}", self.curl))?);
        Ok(())
    }

    /// Stop for now; what is there stays for the next start.
    pub fn pause(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    /// Where it is; a finished fetch is verified here (once).
    pub fn poll(&mut self) -> State {
        let total = self.item.size;
        if self.verified {
            return State::Done;
        }
        let Some(c) = self.child.as_mut() else {
            let done = self.have();
            return if done == 0 {
                State::Idle
            } else {
                State::Paused { done, total }
            };
        };
        match c.try_wait() {
            Ok(None) => State::Running {
                done: self.have(),
                total,
            },
            Ok(Some(status)) => {
                let mut err = String::new();
                if let Some(mut e) = self.child.take().and_then(|mut c| c.stderr.take()) {
                    use std::io::Read;
                    let _ = e.read_to_string(&mut err);
                }
                if !status.success() {
                    return State::Failed(format!("{}: {}", self.item.name, err.trim()));
                }
                match verify(&self.item, &self.path, &mut |_| {}) {
                    Ok(()) => {
                        self.verified = true;
                        State::Done
                    }
                    Err(e) => {
                        // a whole file with the wrong digest is not resumable: it goes
                        if self.have() >= total {
                            let _ = std::fs::remove_file(&self.path);
                        }
                        State::Failed(e)
                    }
                }
            }
            Err(e) => State::Failed(e.to_string()),
        }
    }
}

impl Drop for Fetch {
    fn drop(&mut self) {
        self.pause();
    }
}
