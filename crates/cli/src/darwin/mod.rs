// SPDX-License-Identifier: GPL-2.0-only
//! The Darwin build tools on a Linux host: `beringia` run under the name `target-clang`, `target-clang++`, `xcrun`,
//! `plutil`, `ditto` or `target-iig` (`beringia toolchain setup`'s shims step links TOOLCHAIN/binx86/NAME to this
//! program). XNU's build and the kexts' call them as they would Xcode's. They do what DroidVM's darwin-tool.py did
//! (DroidVM 524d27b, rewritten from its behaviour), with the configuration beside the link
//! (`linux-toolchain.json`), so that the compiler gets the same arguments from either:
//!
//! - **target-clang**, **target-clang++**: the configuration's `clang` (`clangxx`) with the arguments less those in
//!   `drop_args`, then `extra_args`; `-target $GUNYAH_APPLE_TARGET` (default `arm64-apple-ios16.0`) unless the
//!   arguments name a target; `-fuse-ld=<ld>` unless only compiling (`-c`, `-E`, `-S`, `-fsyntax-only`, `--version`,
//!   `-v`); `-Wno-error=unknown-warning-option` last when only compiling. With `MACOS_CCACHE` (the ccache program) a
//!   compile (`-c`) goes through ccache; ccache refuses `-MJ`, so its compile record is first written by the driver
//!   alone (`-fdriver-only`, that option then taken out of the record) and the compile runs without it.
//! - **xcrun**: `-sdk NAME` (iphoneos or the configuration's `sdk`; `macosx` only for `--show-sdk-path` and
//!   `--show-sdk-version`) and `-verbose` before the rest; `--show-sdk-path`, `--show-sdk-version`, `-find TOOL`;
//!   `dwarfdump` and `c++filt` are LLVM's (beside `clang`); any other tool of the configuration's `tools` is run.
//! - **plutil**: `-lint [-s] FILE`, `-convert binary1|xml1|json -o OUT|- FILE`, `-convert FMT -s FILE` (in place) and
//!   `-extract KEY.PATH raw -n FILE`; a file is XML, binary or OpenStep text ([`plist`], [`openstep`]).
//! - **ditto SRC DST**: a directory copied over DST (links as links; modes, times and extended attributes kept), or
//!   a file copied to DST or into it.
//! - **availability.pl**, **availability**: Apple's AvailabilityVersions script, with `availability.dsl` beside the
//!   link: the versions of a platform, the version sets, a template made into a header ([`availability`]).
//! - **target-iig**: refused. DroidVM ran Apple's iig inside Darling, which Beringia does not set up.
//!
//! `GUNYAH_TOOL_TRACE` (a file) gets each command line run without `-c`, appended. A command that is run replaces
//! this process (execv: by its path as given, never looked up in PATH). An invocation not listed above is an error,
//! never a successful no-op: "Darwin tool adapter: ..." and exit status 1.
pub mod availability;
pub mod openstep;
pub mod plist;
pub mod vm_sanitize;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use serde_json::Value as Json;

/// The names this program answers to as a Darwin tool.
pub const TOOLS: [&str; 6] = [
    "xcrun",
    "target-clang",
    "target-clang++",
    "target-iig",
    "plutil",
    "ditto",
];

/// The names this program answers to as Apple's AvailabilityVersions script (`availability`), with its data beside
/// the link ([`availability`]).
pub const AVAILABILITY: [&str; 2] = ["availability.pl", "availability"];

/// The adapter's configuration file, beside the links.
pub const CONFIG: &str = "linux-toolchain.json";

/// What an invocation comes to.
#[derive(Debug, PartialEq)]
pub enum Action {
    /// these bytes on stdout, exit 0
    Print(Vec<u8>),
    /// this command line in place of this process
    Exec(Vec<String>),
    /// `driver` run to its end (it writes the compile record `record`), the record without `-fdriver-only`, then
    /// `exec` in place of this process
    RecordThenExec {
        driver: Vec<String>,
        record: PathBuf,
        exec: Vec<String>,
    },
    /// done (plutil and ditto write their files themselves)
    Done,
}

/// The path this program was started by (execve's first argument, which a Python script saw as `sys.argv[0]`):
/// the link's own path, which `/proc/self/exe` resolves away. A relative one is against the working directory.
#[cfg(target_os = "linux")]
fn started_as() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: getauxval has no preconditions; AT_EXECFN, when present, points at a NUL-terminated string the kernel
    // put on this process's stack, which lives as long as the process
    let p = unsafe { libc::getauxval(libc::AT_EXECFN) } as *const libc::c_char;
    if p.is_null() {
        return None;
    }
    // SAFETY: see above
    let s = unsafe { std::ffi::CStr::from_ptr(p) };
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(s.to_bytes())))
}

#[cfg(not(target_os = "linux"))]
fn started_as() -> Option<PathBuf> {
    None
}

/// The tool named by how this program was started, if it is one: `main`'s first question, before any configuration
/// is read. None: the `beringia` command as usual.
pub fn dispatch() -> Option<ExitCode> {
    let mut args = std::env::args_os();
    let argv0 = PathBuf::from(args.next().unwrap_or_default());
    let invoked = match started_as() {
        Some(p) => absolute(&p),
        None => on_path(&argv0).unwrap_or_else(|| absolute(&argv0)),
    };
    let name = invoked.file_name()?.to_str()?.to_string();
    if AVAILABILITY.contains(&name.as_str()) {
        let args: Vec<String> = args.map(|a| a.to_string_lossy().into_owned()).collect();
        let dir = invoked.parent().map(Path::to_path_buf).unwrap_or_default();
        return Some(availability::main(&name, &dir, &args));
    }
    if !TOOLS.contains(&name.as_str()) {
        return None;
    }
    let args: Vec<String> = args.map(|a| a.to_string_lossy().into_owned()).collect();
    Some(match run(&name, &invoked, args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Darwin tool adapter: {e}");
            ExitCode::FAILURE
        }
    })
}

/// `Path.absolute()`: against the working directory, nothing resolved.
fn absolute(path: &Path) -> PathBuf {
    std::env::current_dir()
        .map(|d| d.join(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

/// A bare name as PATH finds it (where the start path is not known: argv[0] only).
fn on_path(name: &Path) -> Option<PathBuf> {
    if name.components().count() != 1 || name.is_absolute() {
        return None;
    }
    let path = std::env::var_os("PATH")?;
    let found = std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|c| c.is_file())?;
    Some(absolute(&found))
}

fn run(name: &str, invoked: &Path, args: Vec<String>) -> Result<(), String> {
    let dir = invoked.parent().unwrap_or(Path::new("/"));
    let file = dir.join(CONFIG);
    let text = fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let config: Json = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    let env = |k: &str| std::env::var(k).ok();
    let action = match name {
        "target-clang" | "target-clang++" => clang(name.ends_with("++"), args, &config, &env)?,
        "xcrun" => xcrun(args, &config)?,
        "plutil" => plutil(&args)?,
        "ditto" => ditto(&args)?,
        _ => {
            return Err(
                "target-iig is not supported (DroidVM ran Apple's iig in Darling, which Beringia does not set up)"
                    .into(),
            )
        }
    };
    perform(action, &env)
}

fn perform(action: Action, env: &dyn Fn(&str) -> Option<String>) -> Result<(), String> {
    match action {
        Action::Print(b) => {
            let mut out = std::io::stdout().lock();
            out.write_all(&b).and_then(|()| out.flush()).map_err(|e| e.to_string())
        }
        Action::Done => Ok(()),
        Action::Exec(argv) => Err(execute(&argv, env)),
        Action::RecordThenExec { driver, record, exec } => {
            let s = Command::new(&driver[0])
                .args(&driver[1..])
                .status()
                .map_err(|e| format!("{}: {e}", driver[0]))?;
            if !s.success() {
                return Err(format!("{} returned {s}", driver.join(" ")));
            }
            let text = fs::read(&record).map_err(|e| format!("{}: {e}", record.display()))?;
            fs::write(&record, plist::replace_all(&text, b"\"-fdriver-only\", ", b""))
                .map_err(|e| format!("{}: {e}", record.display()))?;
            Err(execute(&exec, env))
        }
    }
}

/// The line GUNYAH_TOOL_TRACE gets for a command line: none for one with an argument `-c`.
pub fn trace_line(argv: &[String]) -> Option<String> {
    (!argv.iter().any(|a| a == "-c")).then(|| format!("{}\n", argv.join(" ")))
}

/// The command line in place of this process (traced first); returns only the error of a failed exec.
fn execute(argv: &[String], env: &dyn Fn(&str) -> Option<String>) -> String {
    let trace = env("GUNYAH_TOOL_TRACE").filter(|t| !t.is_empty());
    if let Some((file, line)) = trace.zip(trace_line(argv)) {
        let written = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&file)
            .and_then(|mut f| f.write_all(line.as_bytes()));
        if let Err(e) = written {
            return format!("{file}: {e}");
        }
    }
    format!("{}: {}", argv[0], execv(argv))
}

/// `os.execv(argv[0], argv)`: the program by its path as given (a bare name in the working directory, never looked
/// up in PATH), SIGPIPE back to its default first (this program ignores it, as Rust programs do).
fn execv(argv: &[String]) -> std::io::Error {
    let c: Vec<std::ffi::CString> = match argv.iter().map(|a| std::ffi::CString::new(a.as_bytes())).collect() {
        Ok(c) => c,
        Err(e) => return std::io::Error::other(e),
    };
    let mut ptrs: Vec<*const libc::c_char> = c.iter().map(|a| a.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    // SAFETY: NUL-terminated strings and a null-terminated array of them, alive across the call; execv returns only
    // on failure
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        libc::execv(ptrs[0], ptrs.as_ptr());
    }
    std::io::Error::last_os_error()
}

/// A string of the configuration (Python's `config[key]`, a missing key the KeyError's text).
fn text(config: &Json, key: &str) -> Result<String, String> {
    match config.get(key) {
        Some(v) => Ok(py_str(v)),
        None => Err(format!("'{key}'")),
    }
}

/// What Python's `str()` makes of a JSON value read into Python (strings as they are).
fn py_str(v: &Json) -> String {
    match v {
        Json::String(s) => s.clone(),
        Json::Null => "None".into(),
        Json::Bool(b) => if *b { "True" } else { "False" }.into(),
        Json::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(i), _, _) => i.to_string(),
            (_, Some(u), _) => u.to_string(),
            (_, _, Some(f)) => plist::float_repr(f),
            _ => n.to_string(),
        },
        other => other.to_string(),
    }
}

fn strings(config: &Json, key: &str) -> Vec<String> {
    config
        .get(key)
        .and_then(Json::as_array)
        .map(|a| a.iter().map(py_str).collect())
        .unwrap_or_default()
}

/// Python truth of a configuration value: absent, null, false, 0, "" and empty containers are false.
fn truthy(v: Option<&Json>) -> bool {
    match v {
        None | Some(Json::Null) => false,
        Some(Json::Bool(b)) => *b,
        Some(Json::Number(n)) => n.as_f64() != Some(0.0),
        Some(Json::String(s)) => !s.is_empty(),
        Some(Json::Array(a)) => !a.is_empty(),
        Some(Json::Object(o)) => !o.is_empty(),
    }
}

const COMPILE_ONLY: [&str; 6] = ["-c", "-E", "-S", "-fsyntax-only", "--version", "-v"];

/// target-clang (`plus`: target-clang++).
pub fn clang(
    plus: bool,
    args: Vec<String>,
    config: &Json,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Action, String> {
    let mut command = vec![text(config, if plus { "clangxx" } else { "clang" })?];
    let drop = strings(config, "drop_args");
    let args: Vec<String> = args.into_iter().filter(|a| !drop.contains(a)).collect();
    let compile_only = args.iter().any(|a| COMPILE_ONLY.contains(&a.as_str()));
    if truthy(config.get("appleclang")) && compile_only && !truthy(config.get("native_compile")) {
        return Err("AppleClang in Darling (\"appleclang\" without \"native_compile\") is not supported".into());
    }
    command.extend(strings(config, "extra_args"));
    if !args
        .iter()
        .any(|a| a == "-target" || a == "--target" || a.starts_with("--target="))
    {
        command.push("-target".into());
        command.push(env("GUNYAH_APPLE_TARGET").unwrap_or_else(|| "arm64-apple-ios16.0".into()));
    }
    if !compile_only {
        command.push(format!("-fuse-ld={}", text(config, "ld")?));
    }
    let tail: Vec<String> = if compile_only {
        vec!["-Wno-error=unknown-warning-option".into()]
    } else {
        vec![]
    };
    let ccache = env("MACOS_CCACHE").filter(|c| !c.is_empty());
    if let Some(ccache) = ccache.filter(|_| args.iter().any(|a| a == "-c") && !command[0].starts_with("/Volumes/")) {
        let (mut record, mut rest) = (None, Vec::new());
        let mut i = 0;
        while i < args.len() {
            if args[i] == "-MJ" {
                record = Some(args.get(i + 1).ok_or("-MJ needs a file")?.clone());
                i += 2;
                continue;
            }
            match args[i].strip_prefix("-MJ") {
                Some(r) => record = Some(r.to_string()),
                None => rest.push(args[i].clone()),
            }
            i += 1;
        }
        let exec = [vec![ccache], command.clone(), rest, tail.clone()].concat();
        return Ok(match record.filter(|r| !r.is_empty()) {
            Some(record) => Action::RecordThenExec {
                driver: [command, args, tail, vec!["-fdriver-only".into()]].concat(),
                record: PathBuf::from(record),
                exec,
            },
            None => Action::Exec(exec),
        });
    }
    Ok(Action::Exec([command, args, tail].concat()))
}

fn line(s: String) -> Action {
    Action::Print(format!("{s}\n").into_bytes())
}

/// xcrun.
pub fn xcrun(mut args: Vec<String>, config: &Json) -> Result<Action, String> {
    let is = |a: &[String], one: &[&str]| one.iter().any(|o| a.len() == 1 && a[0] == *o);
    let path = ["--show-sdk-path", "-show-sdk-path"];
    let version = ["--show-sdk-version", "-show-sdk-version"];
    while args
        .first()
        .is_some_and(|a| matches!(a.as_str(), "-sdk" | "--sdk" | "-verbose" | "--verbose"))
    {
        let option = args.remove(0);
        if option == "-sdk" || option == "--sdk" {
            if args.is_empty() {
                return Err(format!("{option} needs an SDK"));
            }
            let sdk = args.remove(0);
            if sdk == "macosx" && is(&args, &path) {
                // only a header lookup (TargetConditionals.h), which the iPhoneOS SDK has as well
                return Ok(line(text(config, "sdk")?));
            }
            if sdk == "macosx" && is(&args, &version) {
                return Ok(line(text(config, "sdk_version")?));
            }
            if sdk != "iphoneos" && sdk != text(config, "sdk")? {
                return Err(format!(
                    "Unsupported SDK {sdk}; host programs must use native Linux tools"
                ));
            }
        }
    }
    if is(&args, &path) {
        return Ok(line(text(config, "sdk")?));
    }
    if is(&args, &version) {
        return Ok(line(text(config, "sdk_version")?));
    }
    let tools = || config.get("tools").ok_or("'tools'");
    if args.first().is_some_and(|a| a == "-find" || a == "--find") {
        if args.len() != 2 {
            return Err("Invalid tool lookup".into());
        }
        return Ok(line(text(tools()?, &args[1])?));
    }
    if let Some(llvm) = args.first().and_then(|a| match a.as_str() {
        // llvm-dwarfdump prints the DW_AT_* records as dwarfdump does; demangling does not depend on the host
        "dwarfdump" => Some("llvm-dwarfdump"),
        "c++filt" => Some("llvm-cxxfilt"),
        _ => None,
    }) {
        let clang = text(config, "clang")?;
        let dir = Path::new(&clang).parent().unwrap_or(Path::new(""));
        let program = dir.join(llvm).to_string_lossy().into_owned();
        return Ok(Action::Exec([vec![program], args[1..].to_vec()].concat()));
    }
    let tools = tools()?;
    match args.first() {
        Some(tool) if tools.get(tool).is_some() => {
            Ok(Action::Exec([vec![text(tools, tool)?], args[1..].to_vec()].concat()))
        }
        _ => Err(format!("Unsupported xcrun invocation: {}", py_list(&args))),
    }
}

/// A list of strings as Python prints it (`['a', 'b']`), for the messages.
fn py_list(args: &[String]) -> String {
    let items: Vec<String> = args
        .iter()
        .map(|a| format!("'{}'", a.replace('\\', "\\\\").replace('\'', "\\'")))
        .collect();
    format!("[{}]", items.join(", "))
}

fn read_plist(path: &str) -> Result<plist::Value, String> {
    let b = fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    plist::read(&b)
}

/// plutil.
pub fn plutil(args: &[String]) -> Result<Action, String> {
    let unsupported = || format!("Unsupported plutil invocation: {}", py_list(args));
    if (args.len() == 2 || args.len() == 3) && args[0] == "-lint" {
        let silent = args[1] == "-s";
        let paths = if silent { &args[2..] } else { &args[1..] };
        if paths.len() != 1 || paths[0].starts_with('-') {
            return Err(unsupported());
        }
        read_plist(&paths[0])?;
        return Ok(if silent {
            Action::Done
        } else {
            line(format!("{}: OK", paths[0]))
        });
    }
    let in_place;
    let args = if args.len() == 4 && args[0] == "-convert" && args[2] == "-s" {
        // XNU's build combines its symbol sets in place after checking their XML
        in_place = [&args[..2], &["-o".to_string(), args[3].clone(), args[3].clone()]].concat();
        &in_place[..]
    } else {
        args
    };
    if args.len() == 5 && args[0] == "-convert" && args[2] == "-o" {
        let value = read_plist(&args[4])?;
        let data = match args[1].as_str() {
            "json" => plist::json(&value)?,
            "binary1" => plist::binary(&value)?,
            "xml1" => plist::xml(&value)?,
            other => return Err(format!("'{other}'")),
        };
        if args[3] == "-" {
            return Ok(Action::Print(data));
        }
        fs::write(&args[3], data).map_err(|e| format!("{}: {e}", args[3]))?;
        return Ok(Action::Done);
    }
    if args.len() == 5 && args[0] == "-extract" && args[2] == "raw" && args[3] == "-n" {
        let mut value = read_plist(&args[4])?;
        for key in args[1].split('.') {
            value = match value {
                plist::Value::Dict(d) => d.get(key).cloned().ok_or_else(|| format!("'{key}'"))?,
                _ => return Err(format!("{}: {key}: not a dictionary", args[1])),
            };
        }
        return Ok(Action::Print(plist::print_text(&value)?.into_bytes()));
    }
    Err(unsupported())
}

/// The access and modification times of a link itself.
fn link_times(src: &Path, dst: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    let m = fs::symlink_metadata(src)?;
    let times = [
        libc::timespec {
            tv_sec: m.atime() as libc::time_t,
            tv_nsec: m.atime_nsec() as _,
        },
        libc::timespec {
            tv_sec: m.mtime() as libc::time_t,
            tv_nsec: m.mtime_nsec() as _,
        },
    ];
    let c = std::ffi::CString::new(dst.as_os_str().as_bytes())?;
    // SAFETY: a NUL-terminated path and two timespecs, as utimensat takes them
    let r = unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), times.as_ptr(), libc::AT_SYMLINK_NOFOLLOW) };
    if r == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// A file's contents, mode, times and extended attributes (`shutil.copy2` to a file path).
fn copy_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    if let (Ok(a), Ok(b)) = (fs::metadata(src), fs::metadata(dst)) {
        if (a.dev(), a.ino()) == (b.dev(), b.ino()) {
            return Err(std::io::Error::other("are the same file"));
        }
    }
    fs::copy(src, dst)?;
    beringia_runs::py::copystat(src, dst)
}

/// A tree over `dst` (`shutil.copytree(src, dst, symlinks=True, dirs_exist_ok=True)`): every entry is tried, the
/// failures are reported together at the end; a directory gets its mode and times after its entries.
fn copy_tree(src: &Path, dst: &Path, errors: &mut Vec<String>) -> std::io::Result<()> {
    let entries: Vec<fs::DirEntry> = fs::read_dir(src)?.collect::<Result<_, _>>()?;
    fs::create_dir_all(dst)?;
    for e in entries {
        let (from, to) = (e.path(), dst.join(e.file_name()));
        let r = (|| -> std::io::Result<()> {
            let t = e.file_type()?;
            if t.is_symlink() {
                std::os::unix::fs::symlink(fs::read_link(&from)?, &to)?;
                link_times(&from, &to)
            } else if from.is_dir() {
                copy_tree(&from, &to, errors)
            } else {
                copy_file(&from, &to)
            }
        })();
        if let Err(err) = r {
            errors.push(format!("{} -> {}: {err}", from.display(), to.display()));
        }
    }
    if let Err(err) = beringia_runs::py::copystat(src, dst) {
        errors.push(format!("{}: {err}", dst.display()));
    }
    Ok(())
}

/// ditto SRC DST.
pub fn ditto(args: &[String]) -> Result<Action, String> {
    if args.len() != 2 || args[0].starts_with('-') {
        return Err("Only directory/file copying is supported".into());
    }
    let (src, dst) = (Path::new(&args[0]), Path::new(&args[1]));
    if src.is_dir() {
        let mut errors = Vec::new();
        copy_tree(src, dst, &mut errors).map_err(|e| format!("{}: {e}", src.display()))?;
        if !errors.is_empty() {
            return Err(errors.join("; "));
        }
    } else {
        let to = match (dst.is_dir(), src.file_name()) {
            (true, Some(name)) => dst.join(name),
            _ => dst.to_path_buf(),
        };
        copy_file(src, &to).map_err(|e| format!("{} -> {}: {e}", src.display(), to.display()))?;
    }
    Ok(Action::Done)
}

#[cfg(test)]
mod tests;
