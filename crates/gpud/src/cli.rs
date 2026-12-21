// SPDX-License-Identifier: GPL-2.0-or-later
//! The command line, as the C gpud took it:
//!
//! ```text
//! beringia-gpud [-i INSTANCE] [-d DEVICE|loop:PATH] LOADER ICD_JSON [CACHE_DIR]   the rings of a hosted macOS
//! beringia-gpud [ADDRESS:]PORT LOADER ICD_JSON [CACHE_DIR]                        TCP, exactly as xm2v-server
//! ```
//!
//! The instance is -i's, else BERINGIA_INSTANCE's, else 0, read as strtol(3) reads it (so "x" is 0); its device is
//! `/dev/beringia/<N>/gpu` (docs/adr/0019-dynamic-multi-instance.md).

/// Maximum instance number supported by the host module (0..=63).
pub const MAX_INSTANCE: i64 = 63;

/// Per-instance GPU ring device path (ADR 0019).
pub fn gpu_device(instance: u32) -> String {
    format!("/dev/beringia/{instance}/gpu")
}

#[derive(Debug, PartialEq, Eq)]
pub enum Mode {
    /// xnulinux's TCP server: the arguments go to it as they are.
    Tcp,
    /// The rings of a device.
    Ring {
        device: String,
        instance: u32,
        loader: String,
        icd: String,
        cache: Option<String>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// The line does not fit either form: print the usage, exit 2.
    Usage,
    /// The instance is not 0 to 63 (as given).
    Instance(String),
}

/// `[ADDRESS:]PORT`, as xm2v-server takes it: digits, dots and one colon (a path never looks like that).
pub fn tcp_spec(a: &str) -> bool {
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    match a.rfind(':') {
        None => !a.is_empty() && digits(a),
        Some(i) => {
            let (addr, port) = (&a[..i], &a[i + 1..]);
            !port.is_empty() && digits(port) && addr.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        }
    }
}

/// strtol(s, 0, 10): leading blanks, a sign, the digits that follow; 0 when there are none.
fn strtol(s: &str) -> i64 {
    let s = s.trim_start();
    let (neg, rest) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let n = rest
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0i64, |n, d| n.saturating_mul(10).saturating_add((d - b'0') as i64));
    if neg {
        -n
    } else {
        n
    }
}

/// The mode `args` (argv, the program's name first) ask for; `env_instance` is BERINGIA_INSTANCE.
pub fn parse(args: &[String], env_instance: Option<&str>) -> Result<Mode, Error> {
    if args.len() > 1 && tcp_spec(&args[1]) {
        return Ok(Mode::Tcp);
    }
    let mut inst: Option<String> = env_instance.map(str::to_string);
    let mut device: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            i += 1;
            break;
        }
        if !a.starts_with('-') || a.len() == 1 {
            break;
        }
        let (flag, attached) = (&a[..2], &a[2..]);
        let value = if !attached.is_empty() {
            attached.to_string()
        } else {
            i += 1;
            args.get(i).cloned().ok_or(Error::Usage)?
        };
        match flag {
            "-i" => inst = Some(value),
            "-d" => device = Some(value),
            _ => return Err(Error::Usage),
        }
        i += 1;
    }
    let rest = &args[i.min(args.len())..];
    if rest.len() < 2 || rest.len() > 3 {
        return Err(Error::Usage);
    }
    let given = inst.filter(|s| !s.is_empty());
    let n = given.as_deref().map(strtol).unwrap_or(0);
    if device.is_none() && !(0..=MAX_INSTANCE).contains(&n) {
        return Err(Error::Instance(given.unwrap_or_default()));
    }
    let inst_u32 = n.clamp(0, MAX_INSTANCE) as u32;
    let device = device.unwrap_or_else(|| gpu_device(inst_u32));
    Ok(Mode::Ring {
        device,
        instance: inst_u32,
        loader: rest[0].clone(),
        icd: rest[1].clone(),
        cache: rest.get(2).cloned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn tcp_spec_is_digits_dots_and_one_colon() {
        assert!(tcp_spec("17011"));
        assert!(tcp_spec("127.0.0.1:17011"));
        assert!(!tcp_spec("127.0.0.1:"));
        assert!(!tcp_spec(""));
        assert!(!tcp_spec("loop:/tmp/gpu.sock"));
        assert!(!tcp_spec("/usr/lib/libvulkan.so.1"));
        assert!(!tcp_spec("host:80"));
    }

    #[test]
    fn a_port_first_is_tcp() {
        assert_eq!(parse(&args(&["gpud", "127.0.0.1:9", "L", "I"]), None), Ok(Mode::Tcp));
    }

    #[test]
    fn ring_mode_defaults_to_instance_0s_device() {
        let m = parse(&args(&["gpud", "L", "I"]), None).unwrap();
        assert_eq!(
            m,
            Mode::Ring {
                device: "/dev/beringia/0/gpu".into(),
                instance: 0,
                loader: "L".into(),
                icd: "I".into(),
                cache: None
            }
        );
    }

    #[test]
    fn instance_from_the_flag_or_the_environment() {
        let m = parse(&args(&["gpud", "-i", "1", "L", "I", "C"]), Some("0")).unwrap();
        assert!(matches!(m, Mode::Ring { ref device, instance: 1, ref cache, .. }
            if device == "/dev/beringia/1/gpu" && cache.as_deref() == Some("C")));
        let m = parse(&args(&["gpud", "L", "I"]), Some("12")).unwrap();
        assert!(matches!(m, Mode::Ring { ref device, instance: 12, .. } if device == "/dev/beringia/12/gpu"));
    }

    #[test]
    fn a_device_flag_names_the_device() {
        let m = parse(&args(&["gpud", "-d", "loop:/tmp/s", "L", "I"]), None).unwrap();
        assert!(matches!(m, Mode::Ring { ref device, .. } if device == "loop:/tmp/s"));
    }

    #[test]
    fn bad_lines_are_usage_errors() {
        assert_eq!(parse(&args(&["gpud", "L"]), None), Err(Error::Usage));
        assert_eq!(parse(&args(&["gpud", "L", "I", "C", "X"]), None), Err(Error::Usage));
        assert_eq!(parse(&args(&["gpud", "-x", "L", "I"]), None), Err(Error::Usage));
        assert_eq!(
            parse(&args(&["gpud", "-i", "64", "L", "I"]), None),
            Err(Error::Instance("64".into()))
        );
    }
}
