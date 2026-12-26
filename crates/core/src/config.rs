// SPDX-License-Identifier: GPL-2.0-only
//! The user's configuration, `~/.config/beringia/config.toml` (docs/config.md): its keys, their defaults and the
//! values each takes, the file as `beringia config` writes it, and what it gives a run (the `BERINGIA_*` variables
//! [`crate::rules`] fills from it). Moved from `tools/beringia/config.py` (migration step 5) with the same keys,
//! checks, messages and file format. The contents of the file `paths.osk_file` names are never read here.
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// A setting's value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Int(i64),
    Bool(bool),
    Str(String),
}

impl fmt::Display for Value {
    /// As `beringia config get` prints it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Int(n) => write!(f, "{n}"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Str(s) => f.write_str(s),
        }
    }
}

impl Value {
    /// The value in JSON (and in the file: a TOML basic string is a JSON string).
    pub fn json(&self) -> String {
        match self {
            Value::Int(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Str(s) => serde_json::to_string(s).expect("a string is JSON"),
        }
    }
}

/// A key or value the configuration does not take (`beringia config` exits 2 with it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

enum Check {
    Int { lo: i64, hi: i64, multiple_of: Option<i64> },
    IntChoice(&'static [i64]),
    Bool,
    Choice(&'static [&'static str]),
    Str,
    Uuid,
}

enum Default {
    /// The machine's: eight hosted CPUs, or half of Linux's where that is fewer.
    Cpus,
    Int(i64),
    Bool(bool),
    Str(&'static str),
}

struct Key {
    name: &'static str,
    check: Check,
    default: Default,
}

const fn key(name: &'static str, check: Check, default: Default) -> Key {
    Key { name, check, default }
}

/// Every key, in the file's order. Sections are the part before the dot.
const KEYS: &[Key] = &[
    key(
        "cpus",
        Check::Int {
            lo: 1,
            hi: 64,
            multiple_of: None,
        },
        Default::Cpus,
    ),
    key(
        "instance",
        Check::Int {
            lo: 0,
            hi: 63,
            multiple_of: None,
        },
        Default::Int(0),
    ),
    key(
        "memory.low_gib",
        Check::Int {
            lo: 1,
            hi: 3,
            multiple_of: None,
        },
        Default::Int(3),
    ),
    key(
        "memory.high_gib",
        Check::Int {
            lo: 0,
            hi: 128,
            multiple_of: None,
        },
        Default::Int(4),
    ),
    key("display.path", Check::Choice(&["gpu", "software"]), Default::Str("gpu")),
    key(
        "display.width",
        Check::Int {
            lo: 640,
            hi: 4096,
            multiple_of: Some(8),
        },
        Default::Int(1280),
    ),
    key(
        "display.height",
        Check::Int {
            lo: 480,
            hi: 4096,
            multiple_of: None,
        },
        Default::Int(800),
    ),
    key(
        "display.scale",
        Check::Choice(&["default", "larger", "space"]),
        Default::Str("default"),
    ),
    key("display.refresh", Check::IntChoice(&[60, 120, 144]), Default::Int(60)),
    // the borderless windows (docs/superpowers/plans/2026-12-13-borderless-windows.md): macOS's desktop in its window,
    // that window with each macOS window dragged out of it a window of its own, or the windows alone
    key(
        "display.mode",
        Check::Choice(&["desktop", "borderless", "windows"]),
        Default::Str("desktop"),
    ),
    key(
        "display.menubar",
        Check::Choice(&["shown", "hidden"]),
        Default::Str("shown"),
    ),
    key(
        "display.redock",
        Check::Choice(&["full", "explicit"]),
        Default::Str("full"),
    ),
    // GPU selection for beringia-gpud (v0.4.0): "auto", "software", or "vendor:device" hex pair (e.g. "10de:28a0")
    key("display.gpu", Check::Str, Default::Str("auto")),
    key("sound.output", Check::Str, Default::Str("")),
    key("sound.input", Check::Str, Default::Str("")),
    key("sound.mic_on_demand", Check::Bool, Default::Bool(true)),
    key("input.win_as_cmd", Check::Bool, Default::Bool(true)),
    key("input.natural_scroll", Check::Bool, Default::Bool(true)),
    key(
        "input.scroll_speed",
        Check::Choice(&["slow", "medium", "fast"]),
        Default::Str("medium"),
    ),
    key("input.ime_passthrough", Check::Bool, Default::Bool(true)),
    // Single-owner mutually exclusive IME mode (v1.2.0 Option A): "macos" (default, detaches Windows IME on Beringia
    // windows) or "windows" (locks macOS to ASCII so only Windows IME composes).
    key(
        "input.ime_mode",
        Check::Choice(&["macos", "windows"]),
        Default::Str("macos"),
    ),
    key("startup.autostart", Check::Bool, Default::Bool(false)),
    key(
        "startup.on_close",
        Check::Choice(&["keep", "sleep"]),
        Default::Str("keep"),
    ),
    key(
        "startup.idle_suspend_mins",
        Check::Int {
            lo: 0,
            hi: 1440,
            multiple_of: None,
        },
        Default::Int(0),
    ),
    key("network.enabled", Check::Bool, Default::Bool(true)),
    key("network.host_dns", Check::Bool, Default::Bool(true)),
    key("share.drives", Check::Bool, Default::Bool(true)),
    key("share.clipboard", Check::Bool, Default::Bool(true)),
    key("share.clipboard_files", Check::Bool, Default::Bool(true)),
    key("share.windows_dir", Check::Str, Default::Str("")),
    key("guest.trim", Check::Bool, Default::Bool(true)),
    key("guest.sync_timezone", Check::Bool, Default::Bool(true)),
    key("boot.verbose", Check::Bool, Default::Bool(false)),
    key("paths.assets", Check::Str, Default::Str("")),
    key("paths.kdk", Check::Str, Default::Str("")),
    key("paths.osk_file", Check::Str, Default::Str("")),
    // the user's system disk (beringia disk): its VHDX on Windows, and its partition table's GUID in WSL
    key("disk.vhdx", Check::Str, Default::Str("")),
    key("disk.uuid", Check::Uuid, Default::Str("")),
    key("disk.auto_snapshots", Check::Bool, Default::Bool(true)),
    key("disk.grow_pending", Check::Bool, Default::Bool(false)),
    // whose account macOS has: own, the user makes it in macOS's Setup Assistant at the first start; ready, the
    // ready-made account beringia of a warmed image (beringia image warm); unset: ready where a warmed image is, else own
    key("setup.account", Check::Choice(&["", "own", "ready"]), Default::Str("")),
    // developer mode: the run queue's reader, which beringia-ui.exe's queue page runs
    key("dev.queue", Check::Str, Default::Str("")),
];

/// The hosted CPUs of a machine that says nothing, from Linux's CPU count: eight, or half where that is fewer.
pub fn default_cpus(linux_cpus: u32) -> i64 {
    (linux_cpus as i64 / 2).clamp(1, 8)
}

fn section(name: &str) -> Option<&str> {
    name.split_once('.').map(|(s, _)| s)
}

/// Python's repr of a TOML value, for the messages (they are config.py's).
fn repr(v: &toml::Value) -> String {
    match v {
        toml::Value::String(s) => repr_str(s),
        toml::Value::Integer(n) => n.to_string(),
        toml::Value::Float(x) => format!("{x:?}"),
        toml::Value::Boolean(b) => (if *b { "True" } else { "False" }).to_string(),
        toml::Value::Datetime(d) => d.to_string(),
        toml::Value::Array(a) => format!("[{}]", a.iter().map(repr).collect::<Vec<_>>().join(", ")),
        toml::Value::Table(t) => format!(
            "{{{}}}",
            t.iter()
                .map(|(k, v)| format!("{}: {}", repr_str(k), repr(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Python's repr of a string.
pub fn repr_str(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(q);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

/// What a check is given: a value from the file, or the text of `beringia config set KEY TEXT`.
enum Input<'a> {
    Toml(&'a toml::Value),
    Text(&'a str),
}

impl Input<'_> {
    fn repr(&self) -> String {
        match self {
            Input::Toml(v) => repr(v),
            Input::Text(t) => repr_str(t),
        }
    }
}

fn int(name: &str, input: &Input, lo: i64, hi: i64) -> Result<i64, ConfigError> {
    let bad = || {
        ConfigError(format!(
            "{name}: expected integer in [{lo}, {hi}], got {}",
            input.repr()
        ))
    };
    let n = match input {
        Input::Toml(toml::Value::Integer(n)) => *n,
        Input::Toml(_) => return Err(bad()),
        Input::Text(t) => {
            let s = t.trim();
            let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad());
            }
            s.parse::<i64>().map_err(|_| bad())?
        }
    };
    if n < lo || n > hi {
        return Err(ConfigError(format!("{name}: value {n} out of range [{lo}, {hi}]")));
    }
    Ok(n)
}

fn text<'a>(name: &str, input: &'a Input) -> Result<&'a str, ConfigError> {
    let s = match input {
        Input::Toml(toml::Value::String(s)) => s.as_str(),
        Input::Toml(_) => return Err(ConfigError(format!("{name}: expected string, got {}", input.repr()))),
        Input::Text(t) => t,
    };
    if s.contains(['\n', '\r', '\0']) {
        return Err(ConfigError(format!(
            "{name}: string must not contain newlines or NUL bytes"
        )));
    }
    Ok(s)
}

fn is_guid(s: &str) -> bool {
    let groups: Vec<&str> = s.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(g, n)| g.len() == n && g.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn check(k: &Key, input: Input) -> Result<Value, ConfigError> {
    let name = k.name;
    Ok(match &k.check {
        Check::Int { lo, hi, multiple_of } => {
            let n = int(name, &input, *lo, *hi)?;
            if let Some(m) = multiple_of {
                if n % m != 0 {
                    return Err(ConfigError(format!("{name}: value {n} must be a multiple of {m}")));
                }
            }
            Value::Int(n)
        }
        Check::IntChoice(choices) => {
            let lo = *choices.iter().min().expect("choices");
            let hi = *choices.iter().max().expect("choices");
            let n = int(name, &input, lo, hi)?;
            if !choices.contains(&n) {
                let list = choices.iter().map(i64::to_string).collect::<Vec<_>>().join(", ");
                return Err(ConfigError(format!("{name}: expected one of [{list}], got {n}")));
            }
            Value::Int(n)
        }
        Check::Bool => match input {
            Input::Toml(toml::Value::Boolean(b)) => Value::Bool(*b),
            Input::Text(t) => match t.trim().to_lowercase().as_str() {
                "true" | "1" | "yes" | "on" => Value::Bool(true),
                "false" | "0" | "no" | "off" => Value::Bool(false),
                _ => {
                    return Err(ConfigError(format!(
                        "{name}: expected boolean (true/false), got {}",
                        input.repr()
                    )))
                }
            },
            Input::Toml(_) => {
                return Err(ConfigError(format!(
                    "{name}: expected boolean (true/false), got {}",
                    input.repr()
                )))
            }
        },
        Check::Choice(choices) => {
            let s = match &input {
                Input::Toml(toml::Value::String(s)) => Some(s.as_str()),
                Input::Text(t) => Some(*t),
                Input::Toml(_) => None,
            };
            match s {
                Some(s) if choices.contains(&s) => Value::Str(s.to_string()),
                _ => {
                    let list = choices.iter().map(|c| repr_str(c)).collect::<Vec<_>>().join(", ");
                    return Err(ConfigError(format!(
                        "{name}: expected one of [{list}], got {}",
                        input.repr()
                    )));
                }
            }
        }
        Check::Str => Value::Str(text(name, &input)?.to_string()),
        Check::Uuid => {
            let s = text(name, &input)?;
            if !s.is_empty() && !is_guid(s) {
                return Err(ConfigError(format!("{name}: expected a GUID, got {}", input.repr())));
            }
            Value::Str(s.to_lowercase())
        }
    })
}

fn find(name: &str) -> Option<(usize, &'static Key)> {
    KEYS.iter().enumerate().find(|(_, k)| k.name == name)
}

fn unknown_key(name: &str) -> ConfigError {
    let mut all: Vec<&str> = KEYS.iter().map(|k| k.name).collect();
    all.sort_unstable();
    ConfigError(format!(
        "unknown config key: {} (valid keys: {})",
        repr_str(name),
        all.join(", ")
    ))
}

/// Every key's value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    values: Vec<Value>,
}

impl Config {
    /// The defaults, on a machine with `linux_cpus` CPUs.
    pub fn defaults(linux_cpus: u32) -> Config {
        Config {
            values: KEYS
                .iter()
                .map(|k| match k.default {
                    Default::Cpus => Value::Int(default_cpus(linux_cpus)),
                    Default::Int(n) => Value::Int(n),
                    Default::Bool(b) => Value::Bool(b),
                    Default::Str(s) => Value::Str(s.to_string()),
                })
                .collect(),
        }
    }

    /// A configuration file's text: what it sets over the defaults, each value checked.
    pub fn parse(src: &str, linux_cpus: u32) -> Result<Config, ConfigError> {
        let table: toml::Table = src
            .parse()
            .map_err(|e: toml::de::Error| ConfigError(format!("failed to parse: {e}")))?;
        Config::from_table(&table, linux_cpus)
    }

    fn from_table(table: &toml::Table, linux_cpus: u32) -> Result<Config, ConfigError> {
        let mut cfg = Config::defaults(linux_cpus);
        for (k, v) in table {
            if let toml::Value::Table(t) = v {
                if !KEYS.iter().any(|key| section(key.name) == Some(k.as_str())) {
                    return Err(ConfigError(format!("unknown config section: {}", repr_str(k))));
                }
                for (sk, sv) in t {
                    let full = format!("{k}.{sk}");
                    let (i, key) =
                        find(&full).ok_or_else(|| ConfigError(format!("unknown config key: {}", repr_str(&full))))?;
                    cfg.values[i] = check(key, Input::Toml(sv))?;
                }
            } else {
                let (i, key) = find(k)
                    .filter(|(_, key)| section(key.name).is_none())
                    .ok_or_else(|| ConfigError(format!("unknown config key: {}", repr_str(k))))?;
                cfg.values[i] = check(key, Input::Toml(v))?;
            }
        }
        Ok(cfg)
    }

    /// A key's value.
    pub fn get(&self, name: &str) -> Result<&Value, ConfigError> {
        let (i, _) = find(name).ok_or_else(|| unknown_key(name))?;
        Ok(&self.values[i])
    }

    /// Sets a key from text, as `beringia config set KEY TEXT` gives it (`8`, `false`, `on`, a path).
    pub fn set_text(&mut self, name: &str, text: &str) -> Result<Value, ConfigError> {
        let (i, key) = find(name).ok_or_else(|| unknown_key(name))?;
        let v = check(key, Input::Text(text))?;
        self.values[i] = v.clone();
        Ok(v)
    }

    fn entries(&self) -> impl Iterator<Item = (&'static str, &Value)> {
        KEYS.iter().map(|k| k.name).zip(&self.values)
    }

    /// The file's text, as `beringia config` writes it: the top-level keys, then a table per section.
    pub fn to_toml(&self) -> String {
        let mut out = String::from("# Beringia user configuration (managed by `beringia config`)\n\n");
        let mut last: Option<&str> = None;
        for (name, v) in self.entries() {
            match name.split_once('.') {
                None => out.push_str(&format!("{name} = {}\n", v.json())),
                Some((sec, k)) => {
                    if last != Some(sec) {
                        out.push_str(&format!("\n[{sec}]\n"));
                        last = Some(sec);
                    }
                    out.push_str(&format!("{k} = {}\n", v.json()));
                }
            }
        }
        out
    }

    /// The whole configuration in JSON, two spaces an indent (`beringia config show --json`).
    pub fn to_json(&self) -> String {
        let mut out = String::from("{");
        let mut last: Option<&str> = None;
        let mut first = true;
        for (name, v) in self.entries() {
            match name.split_once('.') {
                None => {
                    if last.take().is_some() {
                        out.push_str("\n  }");
                    }
                    out.push_str(if first { "\n" } else { ",\n" });
                    out.push_str(&format!("  \"{name}\": {}", v.json()));
                }
                Some((sec, k)) => {
                    if last != Some(sec) {
                        if last.is_some() {
                            out.push_str("\n  }");
                        }
                        out.push_str(if first { "\n" } else { ",\n" });
                        out.push_str(&format!("  \"{sec}\": {{\n    \"{k}\": {}", v.json()));
                        last = Some(sec);
                    } else {
                        out.push_str(&format!(",\n    \"{k}\": {}", v.json()));
                    }
                }
            }
            first = false;
        }
        if last.is_some() {
            out.push_str("\n  }");
        }
        out.push_str("\n}");
        out
    }

    fn str(&self, name: &str) -> &str {
        match self.get(name) {
            Ok(Value::Str(s)) => s,
            _ => "",
        }
    }

    /// What a run takes from the configuration: (variable, value), filled only where the caller and local.env left
    /// the variable unset ([`crate::rules`]).
    pub fn env(&self) -> Vec<(&'static str, String)> {
        let int = |n: &str| match self.get(n) {
            Ok(Value::Int(i)) => *i,
            _ => 0,
        };
        let flag = |n: &str| match self.get(n) {
            Ok(Value::Bool(true)) => "1",
            _ => "0",
        };
        let mut v = vec![
            ("BERINGIA_NCPUS", int("cpus").to_string()),
            ("BERINGIA_DISPLAY_PATH", self.str("display.path").to_string()),
            (
                "BERINGIA_FB",
                format!("{}x{}", int("display.width"), int("display.height")),
            ),
            ("BERINGIA_NETWORK_ENABLED", flag("network.enabled").to_string()),
            ("BERINGIA_BOOT_VERBOSE", flag("boot.verbose").to_string()),
        ];
        for (var, key) in [
            ("BERINGIA_SHARE_WINDOWS_DIR", "share.windows_dir"),
            ("BERINGIA_ASSETS", "paths.assets"),
            ("BERINGIA_KDK", "paths.kdk"),
            ("BERINGIA_OSK_FILE", "paths.osk_file"),
            ("BERINGIA_SYSTEM_UUID", "disk.uuid"),
            ("BERINGIA_ACCOUNT_MODE", "setup.account"),
        ] {
            if !self.str(key).is_empty() {
                v.push((var, self.str(key).to_string()));
            }
        }
        if int("instance") != 0 {
            v.push(("BERINGIA_INSTANCE", int("instance").to_string()));
        }
        v
    }

    /// [`Config::env`] as shell lines that fill only unset variables (`beringia config env`).
    pub fn env_shell(&self) -> String {
        self.env()
            .into_iter()
            .map(|(var, val)| format!("[ -n \"${{{var}+x}}\" ] || {var}={}\n", shell_quote(&val)))
            .collect()
    }
}

/// A word the shell reads back as `s` (Python's shlex.quote).
pub fn shell_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".into();
    }
    if s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"_@%+=:,./-".contains(&b))
    {
        return s.into();
    }
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

/// Where the configuration is: `BERINGIA_CONFIG`, else the caller's home's `.config/beringia/config.toml`.
/// `caller_home` is [`crate::env::caller_home`]'s answer.
pub fn path(beringia_config: Option<&str>, caller_home: &str) -> PathBuf {
    match beringia_config.filter(|p| !p.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => Path::new(caller_home).join(".config/beringia/config.toml"),
    }
}

/// The configuration in `path`: the defaults when there is no file.
pub fn load(path: &Path, linux_cpus: u32) -> Result<Config, ConfigError> {
    match fs::read_to_string(path) {
        Ok(src) => {
            let table: toml::Table = src
                .parse()
                .map_err(|e: toml::de::Error| ConfigError(format!("failed to parse {}: {e}", path.display())))?;
            Config::from_table(&table, linux_cpus)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Config::defaults(linux_cpus)),
        Err(e) => Err(ConfigError(format!("{}: {e}", path.display()))),
    }
}

/// Writes the configuration to `path` (its directory made; a whole new file put in place).
pub fn save(cfg: &Config, path: &Path) -> Result<(), ConfigError> {
    let io = |e: io::Error| ConfigError(format!("{}: {e}", path.display()));
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(io)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    fs::write(&tmp, cfg.to_toml()).map_err(io)?;
    fs::rename(&tmp, path).map_err(io)
}
