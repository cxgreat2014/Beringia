// SPDX-License-Identifier: GPL-2.0-only
//! One beringia-ui.exe at a time: the first claims a name; a second launch tells the first to show itself and exits
//! (plan, Review Focus 5). Windows: a named mutex and a named auto-reset event. Elsewhere (tests on Linux): a Unix
//! socket in the temporary directory.
use std::io;
use std::time::Duration;

/// Parse `--instance <N>` or `-i <N>` (0..63) from CLI args, falling back to `BERINGIA_INSTANCE` or 0 (v0.6.0).
pub fn parse_instance_arg<I: IntoIterator<Item = String>>(args: I) -> u32 {
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a == "--instance" || a == "-i" {
            if let Some(v) = it.next().and_then(|s| s.parse::<u32>().ok()) {
                if v < 64 {
                    return v;
                }
            }
        } else if let Some(rest) = a.strip_prefix("--instance=") {
            if let Ok(v) = rest.parse::<u32>() {
                if v < 64 {
                    return v;
                }
            }
        }
    }
    std::env::var("BERINGIA_INSTANCE")
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|&v| v < 64)
        .unwrap_or(0)
}

/// Per-instance single-instance mutex/socket name (`Beringia` for instance 0, `Beringia-iN` for N > 0).
pub fn claim_name(instance: u32) -> String {
    if instance == 0 {
        "Beringia".into()
    } else {
        format!("Beringia-i{instance}")
    }
}

pub enum Claim {
    First(Waiter),
    Second,
}

#[cfg(unix)]
pub struct Waiter {
    listener: std::os::unix::net::UnixListener,
    path: std::path::PathBuf,
}

#[cfg(unix)]
pub fn claim(name: &str) -> io::Result<Claim> {
    use std::io::Write;
    use std::os::unix::net::{UnixListener, UnixStream};
    let path = std::env::temp_dir().join(format!("{name}.sock"));
    if let Ok(mut s) = UnixStream::connect(&path) {
        s.write_all(b"show")?;
        return Ok(Claim::Second);
    }
    let _ = std::fs::remove_file(&path); // a socket left by an instance that ended
    let listener = UnixListener::bind(&path)?;
    listener.set_nonblocking(true)?;
    Ok(Claim::First(Waiter { listener, path }))
}

#[cfg(unix)]
impl Waiter {
    /// True when a second launch asked this instance to show itself within `timeout`.
    pub fn wait(&self, timeout: Duration) -> bool {
        let end = std::time::Instant::now() + timeout;
        loop {
            match self.listener.accept() {
                Ok(_) => return true,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => return false,
            }
            if std::time::Instant::now() >= end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[cfg(unix)]
impl Drop for Waiter {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(windows)]
pub struct Waiter {
    event: windows::Win32::Foundation::HANDLE,
    _mutex: windows::Win32::Foundation::HANDLE,
}

// SAFETY: the handles are kernel objects; waiting on them from another thread is what they are for.
#[cfg(windows)]
unsafe impl Send for Waiter {}

#[cfg(windows)]
pub fn claim(name: &str) -> io::Result<Claim> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::{CreateEventW, CreateMutexW, OpenEventW, SetEvent, EVENT_MODIFY_STATE};
    let mutex_name = HSTRING::from(format!("Local\\{name}.instance"));
    let event_name = HSTRING::from(format!("Local\\{name}.show"));
    // SAFETY: plain Win32 calls with owned, NUL-terminated names.
    unsafe {
        let mutex = CreateMutexW(None, true, &mutex_name).map_err(io::Error::other)?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(ev) = OpenEventW(EVENT_MODIFY_STATE, false, &event_name) {
                let _ = SetEvent(ev);
            }
            return Ok(Claim::Second);
        }
        let event = CreateEventW(None, false, false, &event_name).map_err(io::Error::other)?;
        Ok(Claim::First(Waiter { event, _mutex: mutex }))
    }
}

#[cfg(windows)]
impl Waiter {
    pub fn wait(&self, timeout: Duration) -> bool {
        use windows::Win32::Foundation::WAIT_OBJECT_0;
        use windows::Win32::System::Threading::WaitForSingleObject;
        // SAFETY: the event handle lives as long as self.
        unsafe { WaitForSingleObject(self.event, timeout.as_millis().min(u32::MAX as u128) as u32) == WAIT_OBJECT_0 }
    }
}
