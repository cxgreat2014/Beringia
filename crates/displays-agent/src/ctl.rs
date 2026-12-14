// SPDX-License-Identifier: GPL-2.0-only
//! `beringia-displays-agent --ctl`: the agent's socket on stdin and stdout, so that beringia-windows reaches it with
//! `beringia exec -u beringia -- …/beringia-displays-agent --ctl`. Ends when the agent's side closes; if the agent did
//! not say `gone` first (it was killed, WindowServer took it down), `--ctl` says it, so the presenter always closes the
//! windows it shows from display 2.
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::thread;

pub fn run(path: &Path, mut input: impl Read + Send + 'static, out: &mut impl Write) -> io::Result<()> {
    let s = UnixStream::connect(path)?;
    let mut w = s.try_clone()?;
    thread::spawn(move || {
        let _ = io::copy(&mut input, &mut w);
        let _ = w.shutdown(Shutdown::Write);
    });
    let mut gone = false;
    for line in BufReader::new(s).lines() {
        let line = line?;
        gone = line == "gone";
        writeln!(out, "{line}")?;
        out.flush()?;
    }
    if !gone {
        writeln!(out, "gone")?;
        out.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn ctl_relays_both_ways_and_says_gone_when_the_agent_vanishes() {
        let dir = std::env::temp_dir().join(format!("beringia-ctl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sock");
        let l = UnixListener::bind(&path).unwrap();
        let agent = thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            s.write_all(b"display 2560 1440 1280 0 7\n").unwrap();
            let mut line = String::new();
            BufReader::new(s.try_clone().unwrap()).read_line(&mut line).unwrap();
            line // then the agent is gone without a word
        });
        let mut out = Vec::new();
        run(&path, &b"raise 37\n"[..], &mut out).unwrap();
        assert_eq!(agent.join().unwrap(), "raise 37\n");
        assert_eq!(String::from_utf8(out).unwrap(), "display 2560 1440 1280 0 7\ngone\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
