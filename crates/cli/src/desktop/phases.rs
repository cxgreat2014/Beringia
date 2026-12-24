// SPDX-License-Identifier: GPL-2.0-only
//! `beringia phases [-i N] [--timeout SECS]`: say when a booting instance reaches each phase, from what the running
//! system shows (moved from tools/beringia/phases.py, migration step 5). One line a phase, printed when it is reached,
//! in this order (SECONDS: since this program started):
//!
//! ```text
//! BERINGIA_PHASE <phase> done <SECONDS>
//! ```
//!
//! - modules: both kernel modules of the instance are loaded (/proc/modules)
//! - kernel: XNU has started Beringia's kexts: the console channel's driver made its first host call
//!   (native/macos/kexts/BeringiaChannel probes the host when it starts; native/linux/host/chan.c counts the calls in
//!   /sys/class/misc/beringia-chanN/stats, guest_calls), about 3 s into the boot
//! - windowserver: a WindowServer process exists
//! - setup: macOS's own setup is on the screen (a process named Setup Assistant or Language Chooser while nobody is
//!   logged in): an install whose user sets macOS up, at its first start. Its line says `waiting`, not `done`: it is
//!   printed when the setup is seen, and the login is what ends it. A boot without the setup prints no such line.
//! - login: /dev/console belongs to a user account (uid 501 or more: loginwindow gives it to whoever logs in)
//! - desktop: the Dock and Finder are running
//!
//! Nothing is inferred: a phase no signal shows is not printed. The modules and the kernel are seen from this side;
//! the three after them are asked of macOS through the console channel (`beringia exec`; macOS's end is beringia-chand,
//! which `beringia desktop` installs in the run's snapshot), one command that waits for each in turn, started again when
//! the channel does not answer yet or breaks. Ends with 0 when the desktop is reached; otherwise the last line is
//! `BERINGIA_PHASE <phase> failed <SECONDS> <why>` and the status 1 (--timeout passed, default 600 s) or 2 (the run
//! ended: the modules are gone, or XNU halted). With --wait-for-setup the time limit ends when WindowServer runs: from
//! there on a person may be at macOS's setup or its login window for as long as they like, and only the run's own end
//! ends the watch. Run it as the user the channel's device belongs to (the tree's owner).
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Every phase a line can name, in order.
pub const PHASES: [&str; 6] = ["modules", "kernel", "windowserver", "setup", "login", "desktop"];
/// The phases every boot reaches, in order (`setup` is only said when macOS's own setup is seen).
pub const ORDER: [&str; 5] = ["modules", "kernel", "windowserver", "login", "desktop"];
/// What the `setup` line means to the person at the window.
pub const SETUP_HINT: &str = "finish macOS's setup in the window";

/// What macOS runs (/bin/zsh -f): each phase is waited for only after the one before it. The waiting itself starts no
/// process: a launch costs this macOS some 30 ms of CPU (docs/research/2026-12-12-boot-record.md), and a loop of pgrep,
/// stat and sleep five times a second took a fifth of a CPU through the login. zsh's own stat and zselect do the looking
/// and the sleeping (the external ones only if a module is missing); pgrep runs every 0.3 s, and only where no builtin
/// can look: for WindowServer, which is there by the time the channel answers, from the login to the desktop, and,
/// until someone is logged in and at every tenth turn only, for macOS's own setup (once seen, not again).
pub const GUEST: &str = "zmodload zsh/stat zsh/zselect 2> /dev/null
nap() { zselect -t $1 2> /dev/null; (( $? == 1 )) || /bin/sleep 0.$1 }
until /usr/bin/pgrep -x WindowServer > /dev/null; do nap 30; done; print windowserver
n=0 s=0
until { zstat -A u +uid /dev/console 2> /dev/null || u=($(/usr/bin/stat -f %u /dev/console)) } && (( ${u[1]:-0} >= 501 )); do (( s == 0 && n++ % 10 == 0 )) && /usr/bin/pgrep -x 'Setup Assistant|Language Chooser' > /dev/null && { print setup; s=1 }; nap 20; done; print login
until r=$(/usr/bin/pgrep -lx 'Dock|Finder') && [[ $r == *Dock* && $r == *Finder* ]]; do nap 30; done; print desktop
";

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

/// Whether instance `instance` exists in sysfs (`/sys/class/beringia/inst<N>`).
fn instance_active(instance: u32) -> bool {
    let p = format!("{}/class/beringia/inst{instance}", env_or("BERINGIA_SYSFS", "/sys"));
    std::path::Path::new(&p).is_dir()
}

/// When the instance has halted (`/sys/class/beringia/inst<N>/state` starts with "halted"), return its `halt_reason`
/// (`0` = shutdown, `1` = reboot, `2` = panic).
fn halt_reason(instance: u32) -> Option<u32> {
    let p = format!(
        "{}/class/beringia/inst{instance}/state",
        env_or("BERINGIA_SYSFS", "/sys")
    );
    std::fs::read_to_string(p)
        .ok()
        .and_then(|s| crate::run::machine::parse_halt_reason(&s))
}

/// How many host calls macOS's end of the console channel has made (native/linux/host/chan.c's stats); 0 when it says
/// none.
fn guest_calls(instance: u32) -> u64 {
    let p = format!(
        "{}/class/beringia/beringia{instance}-chan/stats",
        env_or("BERINGIA_SYSFS", "/sys")
    );
    let text = std::fs::read_to_string(p).unwrap_or_default();
    let words: Vec<&str> = text.split_whitespace().collect();
    words
        .iter()
        .position(|w| *w == "guest_calls")
        .and_then(|i| words.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

/// The command that asks macOS: BERINGIA_PHASES_EXEC (a shell command line; the tests' stand-in), else the channel.
fn guest_command(instance: u32) -> Command {
    if let Ok(fake) = std::env::var("BERINGIA_PHASES_EXEC") {
        if !fake.is_empty() {
            let mut c = Command::new("/bin/sh");
            c.args(["-c", &format!("exec {fake}")]);
            return c;
        }
    }
    let mut c = Command::new(std::env::current_exe().unwrap_or_else(|_| "beringia".into()));
    c.args([
        "-i",
        &instance.to_string(),
        "--wait",
        "5",
        "exec",
        "-n",
        "--",
        "/bin/zsh",
        "-f",
        "-c",
        GUEST,
    ]);
    c
}

/// The command in macOS, started again when it ends before the desktop.
struct Guest {
    instance: u32,
    proc: Option<Child>,
    buf: Vec<u8>,
    retry_at: Instant,
}

impl Guest {
    /// The lines it has printed within wait.
    fn tokens(&mut self, wait: Duration) -> Vec<String> {
        if self.proc.is_none() {
            if Instant::now() < self.retry_at {
                std::thread::sleep(wait);
                return Vec::new();
            }
            match guest_command(self.instance)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(c) => self.proc = Some(c),
                Err(_) => {
                    self.retry_at = Instant::now() + Duration::from_millis(500);
                    return Vec::new();
                }
            }
            self.buf.clear();
        }
        let out = self.proc.as_mut().and_then(|p| p.stdout.as_mut()).unwrap();
        let mut pfd = libc::pollfd {
            fd: out.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one pollfd
        if unsafe { libc::poll(&mut pfd, 1, wait.as_millis() as i32) } <= 0 {
            return Vec::new();
        }
        let mut data = [0u8; 4096];
        let n = out.read(&mut data).unwrap_or(0);
        if n == 0 {
            // it ended: the channel did not answer, or broke
            self.close();
            self.retry_at = Instant::now() + Duration::from_millis(500);
            return Vec::new();
        }
        self.buf.extend_from_slice(&data[..n]);
        let mut lines = Vec::new();
        while let Some(i) = self.buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=i).collect();
            lines.push(String::from_utf8_lossy(&line).trim().to_string());
        }
        lines
    }

    fn close(&mut self) {
        if let Some(mut p) = self.proc.take() {
            let _ = p.kill();
            let _ = p.wait();
        }
    }
}

/// %g of a number of seconds.
fn g(s: f64) -> String {
    super::super::chan::mux::secs(s)
}

/// WindowServer is ORDER[2]: past it, the next thing is a person's (macOS's setup, the login window).
const PERSON: usize = 3;

/// Whether the time limit holds before phase `done` is reached. `wait_for_setup`: none once WindowServer runs.
/// `from_modules`: none before the modules are loaded either (the system disk is being made, and the limit then
/// counts from the modules' load).
pub fn limited(done: usize, wait_for_setup: bool, from_modules: bool) -> bool {
    !(wait_for_setup && done >= PERSON) && !(from_modules && done == 0)
}

/// Watch instance's boot; the exit status. `wait_for_setup`: no time limit once WindowServer runs. `from_modules`:
/// the limit counts from the modules' load, not from now.
pub fn watch(instance: u32, timeout: f64, wait_for_setup: bool, from_modules: bool, out: &mut dyn Write) -> i32 {
    let t0 = Instant::now();
    let mut done = 0usize;
    let mut say = |phase: &str, state: &str, why: &str| {
        let _ = writeln!(
            out,
            "BERINGIA_PHASE {phase} {state} {:.1}{}",
            t0.elapsed().as_secs_f64(),
            if why.is_empty() {
                String::new()
            } else {
                format!(" {why}")
            }
        );
        let _ = out.flush();
    };
    let mut guest = Guest {
        instance,
        proc: None,
        buf: Vec::new(),
        retry_at: Instant::now(),
    };
    let mut limit_from = t0;
    let mut setup_said = false;
    let code = loop {
        if done == ORDER.len() {
            break 0;
        }
        if limited(done, wait_for_setup, from_modules) && limit_from.elapsed().as_secs_f64() > timeout {
            say(ORDER[done], "failed", &format!("not reached within {} s", g(timeout)));
            break 1;
        }
        let active = instance_active(instance);
        if done == 0 {
            if active {
                say(ORDER[done], "done", "");
                done = 1;
                if from_modules {
                    limit_from = Instant::now();
                }
            } else {
                std::thread::sleep(Duration::from_millis(200));
            }
            continue;
        }
        if !active {
            say(
                ORDER[done],
                "failed",
                "the run ended: the instance is not active any more",
            );
            break 2;
        }
        if let Some(reason) = halt_reason(instance) {
            if reason == 1 {
                // In-guest Restart (`kPERestartCPU`, e.g. LoginWindow Restart / OTA reboot): exit cleanly with code 3
                // without emitting a false `failed` phase so `beringia desktop` can reboot the instance seamlessly.
                break 3;
            }
            say(ORDER[done], "failed", "XNU halted (a panic, or macOS shut down)");
            break 2;
        }
        if done == 1 {
            if guest_calls(instance) > 0 {
                say(ORDER[done], "done", "");
                done = 2;
            } else {
                std::thread::sleep(Duration::from_millis(200));
            }
            continue;
        }
        for token in guest.tokens(Duration::from_millis(500)) {
            // phases already reached are printed again when the command is started again: only the next one counts
            if done < ORDER.len() && token == ORDER[done] {
                say(ORDER[done], "done", "");
                done += 1;
            } else if token == "setup" && done == PERSON && !setup_said {
                say("setup", "waiting", SETUP_HINT);
                setup_said = true;
            }
        }
    };
    guest.close();
    code
}

#[cfg(test)]
mod tests {
    use super::limited;

    #[test]
    fn the_limit_holds_until_the_desktop_unless_a_person_is_at_macos() {
        for done in 0..5 {
            assert!(limited(done, false, false), "phase {done}");
        }
        // where the user sets macOS up: none once WindowServer runs
        assert!(limited(2, true, false));
        assert!(!limited(3, true, false));
        assert!(!limited(4, true, false));
    }

    #[test]
    fn no_limit_before_the_modules_while_the_system_disk_is_being_made() {
        assert!(!limited(0, true, true));
        assert!(!limited(0, false, true));
        // the boot itself keeps it
        assert!(limited(1, true, true));
        assert!(limited(2, false, true));
    }
}
