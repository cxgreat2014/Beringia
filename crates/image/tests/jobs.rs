// SPDX-License-Identifier: GPL-2.0-only
//! `beringia image patch probe-daemon|fs-mount|windows-share|tcc-grant --user` on a stand-in mounted image, owned by
//! the test's own user: what tools/disk/probe-daemon.py (and tests/tools/test_probe_daemon.py), fs-mount.py,
//! windows-share.py and tcc-grant.py did.
#![cfg(unix)]
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use beringia_image::jobs::{fs_mount, probe_daemon, windows_share, Probe};
use beringia_image::patch::{tcc_grant, tcc_grant_user, Owner, TCC_DB};
use beringia_image::sqlite::Db;
use plist::{Dictionary, Value};

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("beringia-jobs-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("mnt/System/Library")).unwrap();
    fs::write(d.join("windowlist"), b"\0").unwrap();
    d
}

fn me(d: &Path) -> Owner {
    let m = fs::metadata(d).unwrap();
    Owner {
        uid: m.uid(),
        gid: m.gid(),
    }
}

fn words(flags: &[&str], label: &str, program: &Path, mount: &Path) -> Vec<String> {
    let mut w: Vec<String> = flags.iter().map(|s| s.to_string()).collect();
    w.extend([
        label.to_string(),
        program.display().to_string(),
        mount.display().to_string(),
    ]);
    w
}

fn job(flags: &[&str], label: &str) -> Dictionary {
    Probe::parse(&words(
        flags,
        label,
        Path::new("/build/tools/macos/windowlist"),
        Path::new("/mnt/image"),
    ))
    .unwrap()
    .job()
}

const AQUA: &[&str] = &["--aqua"];
const LOGINWINDOW: &[&str] = &["--session", "LoginWindow", "--interval", "2"];

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_string().map(str::to_string)).collect())
        .unwrap_or_default()
}

#[test]
fn the_default_session_is_aqua() {
    let p = job(AQUA, "org.beringia.windowlist");
    assert_eq!(strings(p.get("LimitLoadToSessionType")), ["Aqua"]);
    assert!(!p.contains_key("StartInterval") && !p.contains_key("ThrottleInterval"));
    assert_eq!(p.get("RunAtLoad"), Some(&Value::Boolean(true)));
    assert_eq!(job(&["--session", "Aqua"], "org.beringia.windowlist"), p);
}

#[test]
fn a_loginwindow_agent_snapshots_every_interval() {
    let p = job(LOGINWINDOW, "org.beringia.windowlist-lw");
    assert_eq!(strings(p.get("LimitLoadToSessionType")), ["LoginWindow"]);
    assert_eq!(p.get("StartInterval").and_then(Value::as_signed_integer), Some(2));
    // launchd spawns a job at most once every 10 s unless ThrottleInterval says otherwise (launchd.plist(5))
    assert_eq!(p.get("ThrottleInterval").and_then(Value::as_signed_integer), Some(2));
    assert!(!p.contains_key("KeepAlive"));
    assert_eq!(
        strings(p.get("ProgramArguments")),
        ["/usr/local/libexec/beringia/windowlist"]
    );
    assert_eq!(
        p.get("StandardOutPath").and_then(Value::as_string),
        Some("/var/tmp/org.beringia.windowlist-lw.log")
    );
    let k = job(&["--aqua", "--keepalive"], "org.beringia.capture");
    let ka = k.get("KeepAlive").and_then(Value::as_dictionary).unwrap();
    assert_eq!(ka.get("Crashed"), Some(&Value::Boolean(true)));
    assert_eq!(k.get("ThrottleInterval").and_then(Value::as_signed_integer), Some(10));
    let daemon = Probe::parse(&[
        "org.beringia.top".into(),
        "tools/perf/macos-top.sh".into(),
        "240".into(),
        "--x".into(),
        "/mnt".into(),
    ])
    .unwrap();
    assert_eq!(daemon.sessions, None);
    assert_eq!(daemon.args, ["240", "--x"]);
    assert_eq!(
        strings(daemon.job().get("ProgramArguments")),
        ["/usr/local/libexec/beringia/macos-top.sh", "240", "--x"]
    );
}

#[test]
fn two_sessions_get_their_own_label_and_log() {
    let d = scratch("two");
    let (m, prog) = (d.join("mnt"), d.join("windowlist"));
    let mut jobs = Vec::new();
    for (flags, label) in [
        (AQUA, "org.beringia.windowlist"),
        (LOGINWINDOW, "org.beringia.windowlist-lw"),
    ] {
        let (path, said) = probe_daemon(&Probe::parse(&words(flags, label, &prog, &m)).unwrap(), me(&d)).unwrap();
        assert!(said.starts_with(&format!(
            "probe {label} (agent): /usr/local/libexec/beringia/windowlist"
        )));
        jobs.push((
            path.clone(),
            Value::from_file(&path).unwrap().into_dictionary().unwrap(),
        ));
    }
    assert_ne!(jobs[0].0, jobs[1].0);
    for (_, j) in &jobs {
        let log = m.join(format!(
            "private{}",
            j.get("StandardOutPath").unwrap().as_string().unwrap()
        ));
        assert_eq!(fs::metadata(&log).unwrap().mode() & 0o777, 0o666, "{}", log.display());
    }
    assert_eq!(
        fs::metadata(m.join("usr/local/libexec/beringia/windowlist"))
            .unwrap()
            .mode()
            & 0o777,
        0o755
    );
}

#[test]
fn a_label_of_another_kind_is_refused_and_the_same_install_is_fine() {
    let d = scratch("collide");
    let (m, prog) = (d.join("mnt"), d.join("windowlist"));
    let label = "org.beringia.windowlist";
    let install =
        |flags: &[&str], label: &str| probe_daemon(&Probe::parse(&words(flags, label, &prog, &m)).unwrap(), me(&d));
    let (aqua, _) = install(AQUA, label).unwrap();
    let before = fs::read(&aqua).unwrap();
    assert_eq!(install(AQUA, label).unwrap().0, aqua);
    assert_eq!(fs::read(&aqua).unwrap(), before);
    for flags in [LOGINWINDOW, &["--agent"][..], &[][..]] {
        let why = install(flags, label).unwrap_err();
        assert!(why.contains(&format!("{label} is already an agent for Aqua")), "{why}");
        assert_eq!(why.contains(&format!("{label}-lw")), flags == LOGINWINDOW, "{why}");
    }
    assert_eq!(fs::read(&aqua).unwrap(), before);
    assert!(!m.join(format!("Library/LaunchDaemons/{label}.plist")).exists());
    install(&[], "org.beringia.top").unwrap();
    assert!(install(AQUA, "org.beringia.top")
        .unwrap_err()
        .contains("org.beringia.top is already a daemon"));
}

#[test]
fn bad_words_are_refused() {
    let p = Path::new("/p");
    for bad in [
        &["--session", "Loginwindow"][..],
        &["--session"],
        &["--aqua", "--interval", "0"],
        &["--aqua", "--interval", "2s"],
        &["--aqua", "--keepalive", "--interval", "2"],
        &["--aqua", "--session", "LoginWindow"],
        &["--agent", "--aqua"],
        &["--keepalive"],
    ] {
        assert!(Probe::parse(&words(bad, "org.beringia.x", p, p)).is_err(), "{bad:?}");
    }
    assert!(Probe::parse(&words(AQUA, "com.apple.x", p, p)).is_err());
    assert!(Probe::parse(&words(AQUA, "a b", p, p)).is_err());
    assert!(Probe::parse(&["org.beringia.x".into(), "/p".into()]).is_err());
}

#[test]
fn fs_mount_installs_beringia_mount_for_the_drives() {
    let d = scratch("fs");
    let m = d.join("mnt");
    let prog = d.join("beringia-mount");
    fs::write(&prog, [0xcf, 0xfa, 0xed, 0xfe, 0]).unwrap();
    let drives = vec!["Work".to_string(), "My Files".to_string()];
    let said = fs_mount(&prog, &drives, &m, "beringia", me(&d)).unwrap();
    assert!(
        said.starts_with("fs-mount: org.beringia.fs -> /usr/local/libexec/beringia/beringia-mount"),
        "{said}"
    );
    let j = Value::from_file(m.join("Library/LaunchDaemons/org.beringia.fs.plist"))
        .unwrap()
        .into_dictionary()
        .unwrap();
    assert_eq!(
        strings(j.get("ProgramArguments")),
        [
            "/usr/local/libexec/beringia/beringia-mount",
            "-u",
            "beringia",
            "Work",
            "My Files"
        ]
    );
    assert_eq!(j.get("ExitTimeOut").and_then(Value::as_signed_integer), Some(30));
    assert!(fs_mount(&prog, &["../x".into()], &m, "beringia", me(&d))
        .unwrap_err()
        .contains("bad drive name"));
    fs::write(&prog, b"#!/bin/sh\n").unwrap();
    assert!(fs_mount(&prog, &drives, &m, "beringia", me(&d))
        .unwrap_err()
        .contains("is not a Mach-O program"));
}

fn account(m: &Path, name: &str) {
    let users = m.join("private/var/db/dslocal/nodes/Default/users");
    fs::create_dir_all(&users).unwrap();
    fs::create_dir_all(m.join("Users").join(name)).unwrap();
    let mut u = Dictionary::new();
    for (k, v) in [("uid", "501"), ("gid", "20"), ("home", &*format!("/Users/{name}"))] {
        u.insert(k.into(), Value::Array(vec![Value::String(v.into())]));
    }
    Value::Dictionary(u)
        .to_file_binary(users.join(format!("{name}.plist")))
        .unwrap();
}

#[test]
fn windows_share_keeps_the_password_for_root_and_mounts_for_the_account() {
    let d = scratch("share");
    let m = d.join("mnt");
    let (conf, script) = (d.join("client.conf"), d.join("share-mount.sh"));
    fs::write(&script, "#!/bin/sh\n").unwrap();
    let text = "host=192.168.77.1\nuser=beringia\npassword=abc123\noptions=soft\nshare=Desktop\nshare=Work\n";
    fs::write(&conf, text).unwrap();
    let mine = Some(me(&d));
    assert!(windows_share(&conf, &script, &m, "beringia", me(&d), mine)
        .unwrap_err()
        .contains("no account beringia"));
    account(&m, "beringia");
    let said = windows_share(&conf, &script, &m, "beringia", me(&d), mine).unwrap();
    assert_eq!(
        said,
        "windows-share: org.beringia.windows-share for beringia at /Volumes/Desktop, /Volumes/Work from \
         //beringia@192.168.77.1 (/var/tmp/org.beringia.windows-share.log)"
    );
    let kept = m.join("private/var/db/beringia/windows-share.conf");
    assert_eq!(fs::read_to_string(&kept).unwrap(), text);
    assert_eq!(fs::metadata(&kept).unwrap().mode() & 0o777, 0o600);
    assert_eq!(fs::metadata(kept.parent().unwrap()).unwrap().mode() & 0o777, 0o700);
    let j = Value::from_file(m.join("Library/LaunchDaemons/org.beringia.windows-share.plist"))
        .unwrap()
        .into_dictionary()
        .unwrap();
    assert_eq!(
        strings(j.get("ProgramArguments")),
        ["/bin/sh", "/usr/local/libexec/beringia/share-mount.sh", "beringia"]
    );
    let finder = Value::from_file(m.join("Users/beringia/Library/Preferences/com.apple.finder.plist"))
        .unwrap()
        .into_dictionary()
        .unwrap();
    assert_eq!(finder.get("ShowMountedServersOnDesktop"), Some(&Value::Boolean(true)));
    for bad in [
        "host=h\nuser=u\npassword=a b\nshare=S\n",
        "host=h\nuser=u\npassword=p\nshare=../S\n",
        "host=h\nuser=u\npassword=p\n",
        "host=h\nuser=u\npassword=p\noptions=soft;rm\nshare=S\n",
    ] {
        fs::write(&conf, bad).unwrap();
        assert!(
            windows_share(&conf, &script, &m, "beringia", me(&d), mine).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn a_user_grant_seeds_the_accounts_database_from_the_systems() {
    let d = scratch("tcc");
    let m = d.join("mnt");
    let sys = m.join(TCC_DB);
    fs::create_dir_all(sys.parent().unwrap()).unwrap();
    let db = Db::open(&sys, true).unwrap();
    db.query(
        "CREATE TABLE access (service TEXT, client TEXT, client_type INT, auth_value INT, auth_reason INT, \
         auth_version INT, csreq BLOB, flags INT, PRIMARY KEY (service, client, client_type))",
        &[],
    )
    .unwrap();
    drop(db);
    let probe = "/usr/local/libexec/beringia/capture-probe";
    assert!(
        tcc_grant_user(&m, "kTCCServiceScreenCapture", probe, "beringia", me(&d))
            .unwrap_err()
            .contains("no account beringia")
    );
    fs::create_dir_all(m.join("Users/beringia")).unwrap();
    let said = tcc_grant_user(&m, "kTCCServiceScreenCapture", probe, "beringia", me(&d)).unwrap();
    assert_eq!(
        said,
        format!("tcc: kTCCServiceScreenCapture allowed for {probe} (1 row, user database)")
    );
    let user = m.join("Users/beringia").join(TCC_DB);
    let rows = Db::open(&user, false)
        .unwrap()
        .query("SELECT service, client FROM access", &[])
        .unwrap();
    assert_eq!(rows, [["kTCCServiceScreenCapture".to_string(), probe.to_string()]]);
    assert_eq!(fs::metadata(user.parent().unwrap()).unwrap().mode() & 0o777, 0o700);
    let rows = Db::open(&sys, false)
        .unwrap()
        .query("SELECT count(*) FROM access", &[])
        .unwrap();
    assert_eq!(rows[0][0], "0", "the system database is the seed, not granted");
    assert!(tcc_grant(&m, "kTCCServiceScreenCapture", probe)
        .unwrap()
        .ends_with("(1 row, system database)"));
}
