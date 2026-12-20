// SPDX-License-Identifier: GPL-2.0-only
//! `beringia demo chrome [URL] [EXPERIMENT-OPTIONS...]`: boot the hosted macOS with Google Chrome open and leave it
//! running to be watched and used (moved from scripts/run/chrome-demo.sh, migration step 5). The default URL is the
//! offline test page (tools/macos/beringia.html); options (the first starts with -) go to `beringia experiment` as
//! they are, e.g. --do "250:tools/perf/chrome-set.sh before".
//!
//! Before: scripts/apps/fetch-chrome.sh ($BERINGIA_WORK/apps/Google Chrome.app), the CPU Metal bundle
//! (gpu/cpu-metal/scripts/build-bundle.sh), tools/macos/build.sh (cgprobe). The network comes up three seconds after
//! the modules load (beringia net). With beringia-chand built (or BERINGIA_CHAND), the image gets it too.
//!
//! BERINGIA_CHROME_FLAGS (Chrome's flags), BERINGIA_CHROME_BOOT_ARGS (XNU's boot arguments; default the desktop
//! configuration with Metal for applications), BERINGIA_CHROME_SHOTS (screenshot times, default 120,240,360,480),
//! BERINGIA_CHROME_EXTRA_PATCH (more image-patch commands, each taking the mount point from "$MNT"),
//! BERINGIA_FS_DRIVES (NAME=PATH;... as
//! macOS volumes through BeringiaFS), BERINGIA_SSH_KEY (a private key whose .pub goes into authorized_keys; then keys
//! only, unless BERINGIA_SSH_PASSWORDS=1), BERINGIA_SHARES (Windows folders over SMB; default the Windows Desktop when
//! macOS takes no password over ssh; "none" for none).
use std::path::{Component, Path, PathBuf};

pub const DEFAULT_URL: &str = "file:///Users/Shared/beringia.html";
pub const DEFAULT_BOOT_ARGS: &str = "-v debug=0x8 serial=3 -pmap_pcid_disable keepsyms=1 startup_debug=1 rd=disk0 \
     beringia_no_coredump=1 beringia_pci=1 beringia_accel=0 beringia_metal=1 amfi_get_out_of_my_way=1";
/// No first-run dialogs, no keychain, software rendering and compositing, no updater or background traffic, a
/// throwaway profile, and Chrome's own log on stderr (open-app.sh keeps it in /var/tmp). If helpers fail to start,
/// add --no-sandbox.
pub const DEFAULT_FLAGS: &str = "--user-data-dir=/tmp/beringia-chrome --no-first-run --no-default-browser-check \
     --use-mock-keychain --disable-gpu --disable-gpu-compositing --disable-updater-scheduler \
     --disable-component-update --disable-background-networking \
     --disable-features=MachPortRendezvousValidatePeerRequirements --enable-logging=stderr --v=1";

/// What the Windows folders need before the boot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shares {
    /// none: tools/net/beringia-share.sh down
    Down,
    /// smbd missing: nothing (a log line)
    NoSmbd,
    /// tools/net/beringia-share.sh prepare, then the image gets the account and password
    Prepare,
}

/// The demo's machine facts and settings: the variables as the configuration has them (`var` gives "" for unset,
/// `set` whether one is set at all).
pub struct Inputs<'a> {
    pub work: &'a str,
    pub build: &'a str,
    pub state: &'a str,
    pub smbd: bool,
    pub var: &'a dyn Fn(&str) -> Option<String>,
    pub args: &'a [String],
}

/// The experiment the demo runs, and what it says and does around it.
#[derive(Debug)]
pub struct Chrome {
    pub url: String,
    pub boot_args: String,
    pub experiment: Vec<String>,
    pub shares: Shares,
    pub notes: Vec<String>,
}

/// bash's `printf %q` for the printable strings the demo quotes (paths, a URL, names): a backslash before each
/// character the shell would take as syntax; '' for the empty string.
pub fn shell_q(s: &str) -> String {
    if s.is_empty() {
        return "''".into();
    }
    let mut out = String::with_capacity(s.len() + 8);
    for (i, c) in s.chars().enumerate() {
        let special = matches!(
            c,
            ' ' | '\t'
                | '\n'
                | '!'
                | '"'
                | '$'
                | '&'
                | '\''
                | '('
                | ')'
                | '*'
                | ','
                | ';'
                | '<'
                | '>'
                | '?'
                | '['
                | '\\'
                | ']'
                | '^'
                | '`'
                | '{'
                | '|'
                | '}'
        ) || (i == 0 && (c == '#' || c == '~'));
        if special {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `realpath -s`: absolute, with . and .. taken out, symbolic links kept (the .pub sits next to the name given).
pub fn absolute(p: &str) -> PathBuf {
    let p = Path::new(p);
    let full = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(p)
    };
    let mut out = PathBuf::from("/");
    for c in full.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(n) => out.push(n),
            _ => {}
        }
    }
    out
}

fn is_exec(p: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// The experiment chrome-demo.sh ran: its arguments, as it passed them to experiment.sh.
pub fn chrome(i: &Inputs) -> Result<Chrome, String> {
    let var = |n: &str| (i.var)(n).unwrap_or_default();
    let set = |n: &str| (i.var)(n).is_some();
    let mut args = i.args.to_vec();
    // an experiment option in first place (it starts with -) keeps the default URL
    let url = match args.first() {
        Some(a) if !a.is_empty() && !a.starts_with('-') => args.remove(0),
        _ => DEFAULT_URL.to_string(),
    };
    let app = format!("{}/apps/Google Chrome.app", i.work);
    let bundle = format!("{}/gpu/dist/XnuCpuMetal.bundle", i.work);
    let cgprobe = format!("{}/tools/macos/cgprobe", i.build);
    let chand = match var("BERINGIA_CHAND") {
        c if c.is_empty() => format!("{}/tools/beringia/beringia-chand", i.build),
        c => c,
    };
    let fsmount = match var("BERINGIA_FSD_OUT") {
        f if f.is_empty() => format!("{}/fs/beringia-mount", i.build),
        f => format!("{f}/beringia-mount"),
    };
    if !Path::new(&app).is_dir() {
        return Err(format!("no {app} (scripts/apps/fetch-chrome.sh)"));
    }
    if !Path::new(&bundle).is_dir() {
        return Err(format!("no {bundle} (gpu/cpu-metal/scripts/build-bundle.sh)"));
    }
    if !is_exec(&cgprobe) {
        return Err(format!("no {cgprobe} (cargo xtask macos cgprobe)"));
    }
    let mut key = var("BERINGIA_SSH_KEY");
    if !key.is_empty() {
        if !Path::new(&format!("{key}.pub")).is_file() {
            return Err(format!("no {key}.pub (BERINGIA_SSH_KEY)"));
        }
        // the image patch runs from the repository root: a relative path must not depend on the caller's directory
        key = absolute(&key).display().to_string();
    }
    let boot_args = match var("BERINGIA_CHROME_BOOT_ARGS") {
        b if b.is_empty() => DEFAULT_BOOT_ARGS.to_string(),
        b => b,
    };
    let flags = match var("BERINGIA_CHROME_FLAGS") {
        f if f.is_empty() => DEFAULT_FLAGS.to_string(),
        f => f,
    };
    let q = shell_q;
    let mut notes = Vec::new();
    // one shell command line; the experiment appends the mount point to its last command and sets MNT
    let mnt = "\"$MNT\"";
    let mut patch = format!(
        "\"$BERINGIA_CLI\" image patch copy-into {} /Library/GPUBundles/XnuCpuMetal.bundle {mnt}",
        q(&bundle)
    );
    patch += &format!(
        " && \"$BERINGIA_CLI\" image patch copy-into {} {} {mnt}",
        q(&app),
        q("/Applications/Google Chrome.app")
    );
    patch += &format!(
        " && \"$BERINGIA_CLI\" image patch copy-into tools/macos/beringia.html /Users/Shared/beringia.html {mnt}"
    );
    // the flags are separate words
    patch += &format!(
        " && \"$BERINGIA_CLI\" image patch probe-daemon --aqua org.beringia.openapp tools/macos/open-app.sh {} {flags} {} {mnt}",
        q("/Applications/Google Chrome.app"),
        q(&url)
    );
    patch += &format!(
        " && \"$BERINGIA_CLI\" image patch probe-daemon --aqua org.beringia.cgprobe {} --delay 120 --rounds 6 --interval 60 {mnt}",
        q(&cgprobe)
    );
    let sound = format!("{}/tools/audio/BeringiaAudio.driver", i.build);
    if Path::new(&sound).is_dir() {
        patch += &format!(
            " && \"$BERINGIA_CLI\" image patch copy-into {} /Library/Audio/Plug-Ins/HAL/BeringiaAudio.driver {mnt}",
            q(&sound)
        );
    } else {
        notes.push(format!(
            "no {sound} (cargo xtask macos audio-hal): no sound card in this run"
        ));
    }
    if is_exec(&chand) {
        patch += &format!(" && \"$BERINGIA_CLI\" image patch chan-daemon {} {mnt}", q(&chand));
    } else {
        notes.push(format!(
            "no {chand} (cargo xtask macos chand): no console channel daemon in this run"
        ));
    }
    let mut fs_do = Vec::new();
    let drives = var("BERINGIA_FS_DRIVES");
    if !drives.is_empty() {
        if !is_exec(&fsmount) {
            return Err(format!("no {fsmount} (cargo xtask macos fs-mount)"));
        }
        let names: Vec<String> = drives
            .split(';')
            .filter(|e| !e.is_empty())
            .map(|e| q(e.split('=').next().unwrap_or("")))
            .collect();
        patch += &format!(
            " && \"$BERINGIA_CLI\" image patch fs-mount {} {} {mnt}",
            q(&fsmount),
            names.join(" ")
        );
        fs_do = vec!["--do".to_string(), "3:tools/fs/beringia-fs.sh up".to_string()];
    }
    let extra = var("BERINGIA_CHROME_EXTRA_PATCH");
    if !extra.is_empty() {
        patch += &format!(" && {extra}");
    }
    // Windows folders: this run's account and password now, smbd once the network is up. The default share (the
    // Windows Desktop, read-write) only when macOS takes no password over ssh; BERINGIA_SHARES set is honoured.
    let passwords = !matches!(var("BERINGIA_SSH_PASSWORDS").as_str(), "" | "0");
    let mut shares_value = var("BERINGIA_SHARES");
    if !set("BERINGIA_SHARES") && (key.is_empty() || passwords) {
        notes.push(
            "no Windows folders by default: macOS takes a password over ssh (set BERINGIA_SSH_KEY, or BERINGIA_SHARES)"
                .into(),
        );
        shares_value = "none".into();
    }
    let shares = if shares_value == "none" {
        Shares::Down
    } else if !i.smbd {
        notes.push("no smbd (apt install samba samba-vfs-modules): no Windows folders".into());
        Shares::NoSmbd
    } else {
        patch += &format!(
            " && \"$BERINGIA_CLI\" image patch windows-share {} {mnt}",
            q(&format!("{}/share/client.conf", i.state))
        );
        Shares::Prepare
    };
    // the key goes into the golden account's home
    patch += " && \"$BERINGIA_CLI\" image patch remote-login";
    if !key.is_empty() {
        patch += &format!(" --key {}", q(&format!("{key}.pub")));
    }
    if passwords {
        patch += " --allow-passwords";
    }
    let shots = match var("BERINGIA_CHROME_SHOTS") {
        s if s.is_empty() => "120,240,360,480".to_string(),
        s => s,
    };
    let mut experiment = vec![
        "--note".to_string(),
        format!("Chrome: {url} ({flags})"),
        "--shots".into(),
        shots,
        "--grep".into(),
        "Google Chrome|Chrome Helper|crash".into(),
        "--do".into(),
        "3:\"$BERINGIA_CLI\" net up".into(),
    ];
    experiment.extend(fs_do);
    experiment.extend(["--image-patch".to_string(), patch, "--keep-running".into()]);
    experiment.extend(args);
    Ok(Chrome {
        url,
        boot_args,
        experiment,
        shares,
        notes,
    })
}

/// `beringia demo chrome`: the experiment above, left running, and how to watch it and end it.
pub fn run_chrome(env: &beringia_core::Env, sys: &super::sys::Sys, args: &[String]) -> Result<(), String> {
    use super::common::{log, num, var};
    if !sys.is_root() {
        return Err("run as root (wsl -u root)".into());
    }
    let smbd = std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| is_exec(&d.join("smbd").display().to_string())));
    let get = |n: &str| env.get(n).map(str::to_string);
    let c = chrome(&Inputs {
        work: var(env, "BERINGIA_WORK"),
        build: var(env, "BERINGIA_BUILD"),
        state: var(env, "BERINGIA_STATE"),
        smbd,
        var: &get,
        args,
    })?;
    for n in &c.notes {
        log(n);
    }
    let bi: u32 = num(env, "bi", 0);
    let share = env.root().join("tools/net/beringia-share.sh");
    match c.shares {
        Shares::Down => {
            let _ = sys
                .tool(&share.display().to_string())
                .arg("down")
                .stdout(std::process::Stdio::null())
                .status();
        }
        Shares::NoSmbd => {}
        Shares::Prepare => {
            // a new password replaces the one of a run that may still be going: the experiment would refuse it anyway
            if super::machine::active(sys, bi) {
                return Err(format!(
                    "a run of instance {bi} is still active: end it with beringia stop --run"
                ));
            }
            if !sys
                .tool(&share.display().to_string())
                .arg("prepare")
                .status()
                .is_ok_and(|s| s.success())
            {
                return Err("tools/net/beringia-share.sh prepare failed".into());
            }
        }
    }
    log(&format!(
        "Chrome on {}, {} CPUs, {}",
        var(env, "BERINGIA_GOLDEN"),
        var(env, "BERINGIA_NCPUS"),
        c.url
    ));
    // The boot reads the configuration again (local.env included): a local.env that sets BERINGIA_BOOT_ARGS with
    // NAME=VALUE rather than : "${NAME:=VALUE}" replaces the demo's, as it did chrome-demo.sh's.
    std::env::set_var("BERINGIA_BOOT_ARGS", &c.boot_args);
    let env = beringia_core::Env::load(env.root()).map_err(|e| e.to_string())?;
    let o = super::experiment::parse(&c.experiment)?;
    super::experiment::experiment(&env, sys, &o)?;
    let e = if var(&env, "BERINGIA_INSTANCE").is_empty() {
        String::new()
    } else {
        format!("BERINGIA_INSTANCE={bi} ")
    };
    // the window is built beside this program (cargo xtask build); else the name, as cargo xtask install links it
    let viewer = std::env::current_exe()
        .ok()
        .and_then(|p| Some(p.parent()?.join("beringia-viewer")))
        .filter(|p| p.is_file())
        .map_or_else(|| "beringia-viewer".to_string(), |p| p.display().to_string());
    log("running. Watch and use it on WSLg (as root):");
    println!("  env {e}DISPLAY=:0 WAYLAND_DISPLAY=wayland-0 XDG_RUNTIME_DIR=/mnt/wslg/runtime-dir {viewer}");
    println!("End it: {e}beringia stop --run && {e}beringia net down");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::fs;

    #[test]
    fn shell_q_is_bashs_printf_q() {
        for s in [
            "",
            "/a/b",
            "/Applications/Google Chrome.app",
            "https://e.com/a?b=c&d=(1)",
            "~x",
            "a~b",
            "#x",
            "a#b",
            "x'y\"z",
            "a,b;c",
        ] {
            let bash = std::process::Command::new("bash")
                .args(["-c", "printf %q \"$1\"", "_", s])
                .output()
                .unwrap();
            assert_eq!(shell_q(s), String::from_utf8(bash.stdout).unwrap(), "{s:?}");
        }
    }

    #[test]
    fn realpath_s_keeps_links_and_takes_out_dots() {
        assert_eq!(absolute("/a/./b/../c"), PathBuf::from("/a/c"));
        assert_eq!(absolute("k"), std::env::current_dir().unwrap().join("k"));
    }

    /// The fixtures are what chrome-demo.sh (03e8407) passed experiment.sh, recorded by s5/record-chrome.sh with its
    /// paths under /tmp/chromefx and smbd installed; here the same layout under a directory of this test's.
    #[test]
    fn chrome_demo_builds_the_same_image_patch() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/chrome");
        let mut cases = 0;
        for case in fs::read_dir(&fixtures).unwrap().flatten() {
            let dir = case.path();
            let name = case.file_name().to_string_lossy().to_string();
            let fx = std::env::temp_dir().join(format!("beringia-chromefx-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&fx);
            for d in [
                "work/apps/Google Chrome.app",
                "work/gpu/dist/XnuCpuMetal.bundle",
                "build/tools/macos",
                "build/tools/beringia",
                "build/fs",
                "keys",
            ] {
                fs::create_dir_all(fx.join(d)).unwrap();
            }
            let exec = |p: PathBuf| {
                use std::os::unix::fs::PermissionsExt;
                fs::write(&p, "").unwrap();
                fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
            };
            exec(fx.join("build/tools/macos/cgprobe"));
            exec(fx.join("build/fs/beringia-mount"));
            fs::write(fx.join("keys/id"), "").unwrap();
            fs::write(fx.join("keys/id.pub"), "").unwrap();
            let machine = fs::read_to_string(dir.join("machine")).unwrap();
            if machine.contains("sound") {
                fs::create_dir_all(fx.join("build/tools/audio/BeringiaAudio.driver")).unwrap();
            }
            if machine.contains("chand") {
                exec(fx.join("build/tools/beringia/beringia-chand"));
            }
            let here = fx.display().to_string();
            let swap = |s: &str| s.replace("/tmp/chromefx", &here);
            let vars: BTreeMap<String, String> = fs::read_to_string(dir.join("env"))
                .unwrap()
                .lines()
                .filter_map(|l| l.split_once('='))
                .map(|(k, v)| (k.to_string(), swap(v)))
                .collect();
            let nul = |f: &str| -> Vec<String> {
                let b = fs::read_to_string(dir.join(f)).unwrap();
                b.split_terminator('\0').map(swap).collect()
            };
            let (args, expected) = (nul("args"), nul("expected"));
            let work = format!("{here}/work");
            let build = format!("{here}/build");
            let get = |n: &str| vars.get(n).cloned();
            let c = chrome(&Inputs {
                work: &work,
                build: &build,
                state: "/run/beringia",
                smbd: true,
                var: &get,
                args: &args,
            })
            .unwrap();
            assert_eq!(c.experiment, expected, "case {name}");
            let _ = fs::remove_dir_all(&fx);
            cases += 1;
        }
        assert_eq!(cases, 5);
    }
}
