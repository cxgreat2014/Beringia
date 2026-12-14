// SPDX-License-Identifier: GPL-2.0-only
//! The console channel: a shell or a command in the hosted macOS without the network (moved from
//! tools/beringia/beringia, migration step 5).
//!
//! `beringia [-i N] [--chan PATH] [--wait SECS] exec [-u USER] [-C DIR] [-e NAME=VALUE]... [-t] [-n] [--] CMD [ARG...]`
//! runs CMD with its ARGs as given (no shell), streams its stdout and stderr here, feeds it this program's stdin (-n:
//! none) and exits with its exit status (128 + N for signal N, 255 when the channel fails); -t runs it on a
//! pseudo-terminal. `console` starts the user's login shell on a pty. USER defaults to macOS's beringia account, else
//! root. `ping` prints what answered on macOS's end.
//!
//! The channel is instance N's /dev/beringia-chan (instance 1's /dev/beringia-chan1); BERINGIA_CHAN or --chan names
//! another (unix:PATH: a test daemon on a Unix socket). One process holds it at a time: the first command starts
//! `beringia mux`, which holds it and multiplexes every command's sessions, and exits when it has had no client for
//! --idle seconds (default 30). The protocol is native/include/beringia/chan.h and tools/beringia/README.md; the macOS
//! end is beringia-chand (tools/beringia/chand.c).
pub mod mux;
pub mod proto;
pub mod session;

/// The channel options every channel command takes.
#[derive(Debug, Clone)]
pub struct Target {
    pub instance: u32,
    pub chan: String,
    pub wait: f64,
    pub idle: f64,
}

impl Target {
    /// -i, --chan (else BERINGIA_CHAN), the instance's device by default.
    pub fn new(instance: Option<u32>, chan: Option<String>, wait: f64, idle: f64) -> Result<Target, (u8, String)> {
        let instance = match instance {
            Some(i) => i,
            None => match std::env::var("BERINGIA_INSTANCE").unwrap_or_default().as_str() {
                "" => 0,
                v => v
                    .parse()
                    .map_err(|_| (2u8, format!("BERINGIA_INSTANCE={v}: want a number")))?,
            },
        };
        let chan = chan
            .or_else(|| std::env::var("BERINGIA_CHAN").ok().filter(|c| !c.is_empty()))
            .unwrap_or_else(|| {
                format!(
                    "/dev/beringia-chan{}",
                    if instance > 0 {
                        instance.to_string()
                    } else {
                        String::new()
                    }
                )
            });
        Ok(Target {
            instance,
            chan,
            wait,
            idle,
        })
    }
}
