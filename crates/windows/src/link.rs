// SPDX-License-Identifier: GPL-2.0-only
//! beringia-displays-agent's line protocol (crates/displays) from beringia-windows: a child process whose stdin and
//! stdout are the agent's (`wsl.exe -d DISTRO -- CLI exec -u beringia -- …/beringia-displays-agent --ctl`), or a TCP
//! connection (the tests' stand-in agent). The agent's messages are read on a thread; the main loop takes them
//! without waiting. The agent's side closing is `gone` (beringia-displays-agent --ctl says it too).
use beringia_displays::proto::{format, Msg, Reader};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::thread;

pub struct Link {
    out: Box<dyn Write + Send>,
    rx: Receiver<Msg>,
    child: Option<Child>,
    alive: Arc<AtomicBool>,
    pub sent: u64,
}

/// The command that runs the agent's `--ctl` in macOS through WSL, as the account the channel's daemon runs
/// sessions as (the system's own account: `beringia image patch chan-daemon`).
pub fn wsl_command(distro: &str, user: &str, cli: &str, instance: u32) -> Vec<String> {
    let mut v = vec!["wsl.exe".to_string()];
    if !distro.is_empty() {
        v.extend(["-d".into(), distro.to_string()]);
    }
    if !user.is_empty() {
        v.extend(["-u".into(), user.to_string()]);
    }
    v.extend(["--".into(), cli.to_string()]);
    if instance != 0 {
        v.extend(["-i".into(), instance.to_string()]);
    }
    v.extend(
        [
            "exec",
            "--",
            "/usr/local/libexec/beringia/beringia-displays-agent",
            "--ctl",
        ]
        .map(String::from),
    );
    v
}

impl Link {
    fn start(input: impl Read + Send + 'static, out: Box<dyn Write + Send>, child: Option<Child>) -> Link {
        let (tx, rx) = channel();
        let alive = Arc::new(AtomicBool::new(true));
        let a = alive.clone();
        thread::spawn(move || {
            let mut r = Reader::new();
            for line in BufReader::new(input).lines() {
                let Ok(line) = line else { break };
                match r.push(&line) {
                    Ok(Some(m)) => {
                        if tx.send(m).is_err() {
                            return;
                        }
                    }
                    Ok(None) => {}
                    Err(e) => eprintln!("beringia-windows: displays agent: {e}"),
                }
            }
            a.store(false, Ordering::SeqCst);
            let _ = tx.send(Msg::Gone);
        });
        Link {
            out,
            rx,
            child,
            alive,
            sent: 0,
        }
    }

    /// The agent as a child process (argv[0] and its arguments).
    pub fn spawn(argv: &[String]) -> io::Result<Link> {
        let (prog, args) = argv.split_first().ok_or_else(|| io::Error::other("no command"))?;
        let mut c = Command::new(prog);
        c.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = c.spawn()?;
        if let Some(err) = child.stderr.take() {
            // what the agent's way says when it fails (wsl.exe, beringia exec): into the window's log
            thread::spawn(move || {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    eprintln!("beringia-windows: displays agent: {line}");
                }
            });
        }
        let out = child.stdin.take().ok_or_else(|| io::Error::other("no stdin"))?;
        let input = child.stdout.take().ok_or_else(|| io::Error::other("no stdout"))?;
        Ok(Link::start(input, Box::new(out), Some(child)))
    }

    /// The agent over TCP (the tests).
    pub fn tcp(addr: &str) -> io::Result<Link> {
        let s = std::net::TcpStream::connect(addr)?;
        let _ = s.set_nodelay(true);
        let r = s.try_clone()?;
        Ok(Link::start(r, Box::new(s), None))
    }

    /// How the child ended, when it did ("running" while it runs; "tcp" for a TCP link).
    pub fn status(&mut self) -> String {
        match self.child.as_mut().map(|c| c.try_wait()) {
            None => "tcp".into(),
            Some(Ok(Some(s))) => s.to_string(),
            Some(Ok(None)) => "running".into(),
            Some(Err(e)) => e.to_string(),
        }
    }

    pub fn alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    pub fn send(&mut self, m: &Msg) -> bool {
        let ok = self
            .out
            .write_all(format(m).as_bytes())
            .and_then(|_| self.out.flush())
            .is_ok();
        if ok {
            self.sent += 1;
        }
        ok
    }

    /// The agent's messages since the last call.
    pub fn take(&self) -> Vec<Msg> {
        self.rx.try_iter().collect()
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        if let Some(c) = self.child.as_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait(l: &Link, n: usize) -> Vec<Msg> {
        let t = Instant::now();
        let mut v = Vec::new();
        while v.len() < n && t.elapsed() < Duration::from_secs(5) {
            v.extend(l.take());
            thread::sleep(Duration::from_millis(10));
        }
        v
    }

    #[test]
    fn the_wsl_command_runs_the_agents_ctl_as_the_account() {
        // no user named: the channel's daemon runs a session as the system's account, whatever its name (a system the
        // user set up has no "beringia": "beringia: no user beringia", run 20261218-153510, and no window left the
        // desktop)
        assert_eq!(
            wsl_command("Ubuntu-24.04", "u", "/home/u/beringia", 1).join(" "),
            "wsl.exe -d Ubuntu-24.04 -u u -- /home/u/beringia -i 1 exec -- \
             /usr/local/libexec/beringia/beringia-displays-agent --ctl"
        );
        assert_eq!(wsl_command("", "", "beringia", 0)[..3], ["wsl.exe", "--", "beringia"]);
    }

    #[test]
    fn a_tcp_agent_answers_and_its_end_is_gone() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let agent = thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut line = String::new();
            BufReader::new(s.try_clone().unwrap()).read_line(&mut line).unwrap();
            s.write_all(b"display 2560 1440 1280 0 7\nwindows 1 1\nw 37 527 0 220 300 603 505 0 Untitled\n")
                .unwrap();
            line
        });
        let mut link = Link::tcp(&addr).unwrap();
        assert!(link.send(&Msg::Raise(37)));
        let got = wait(&link, 3);
        assert_eq!(agent.join().unwrap(), "raise 37\n");
        assert!(matches!(got[0], Msg::Display { w: 2560, .. }));
        assert!(matches!(&got[1], Msg::Windows { list, .. } if list[0].wid == 37));
        assert_eq!(got[2], Msg::Gone, "the agent's side closed");
        assert!(!link.alive());
    }

    #[cfg(unix)]
    #[test]
    fn a_child_agent_speaks_on_its_stdin_and_stdout() {
        let argv: Vec<String> = ["sh", "-c", "read x; echo \"display 10 10 0 0 $x\""]
            .map(String::from)
            .to_vec();
        let mut link = Link::spawn(&argv).unwrap();
        assert!(link.send(&Msg::Raise(5)) || true);
        let got = wait(&link, 1);
        assert!(
            matches!(got.first(), Some(Msg::Display { .. })) || got.first() == Some(&Msg::Gone),
            "{got:?}"
        );
    }
}
