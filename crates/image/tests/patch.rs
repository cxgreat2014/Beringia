// SPDX-License-Identifier: GPL-2.0-only
//! `beringia image patch`'s changes on a stand-in mounted image (a directory with System/Library), owned by the test's
//! own user (root:wheel in a real image): what tools/disk/copy-into.py and chan-daemon.py did.
#![cfg(unix)]
use std::fs;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use beringia_image::patch::{
    chan_daemon, chand_plist, copy_into, displays_agent, displays_plist, spans_displays, tcc_grant, Owner, TCC_DB,
};
use beringia_image::sqlite::Db;

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("beringia-patch-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("mnt/System/Library")).unwrap();
    d
}

fn me(d: &Path) -> Owner {
    let m = fs::metadata(d).unwrap();
    Owner {
        uid: m.uid(),
        gid: m.gid(),
    }
}

fn mode(p: &Path) -> u32 {
    fs::symlink_metadata(p).unwrap().mode() & 0o7777
}

/// What Python's plistlib.dumps wrote for the daemon (tools/disk/chan-daemon.py, user beringia).
const PLISTLIB: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>KeepAlive</key>\n\t<true/>\n\t<key>Label</key>\n\t<string>org.beringia.chand</string>\n\t<key>ProcessType</key>\n\t<string>Interactive</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>/usr/local/libexec/beringia/beringia-chand</string>\n\t\t<string>-u</string>\n\t\t<string>beringia</string>\n\t</array>\n\t<key>RunAtLoad</key>\n\t<true/>\n\t<key>StandardErrorPath</key>\n\t<string>/var/tmp/org.beringia.chand.log</string>\n\t<key>StandardOutPath</key>\n\t<string>/var/tmp/org.beringia.chand.log</string>\n\t<key>ThrottleInterval</key>\n\t<integer>5</integer>\n</dict>\n</plist>\n";

#[test]
fn a_tree_goes_in_with_its_links_modes_and_times_owned_and_not_group_writable() {
    let d = scratch("tree");
    let src = d.join("Thing.bundle");
    fs::create_dir_all(src.join("Contents/MacOS")).unwrap();
    fs::write(src.join("Contents/Info.plist"), "info").unwrap();
    fs::write(src.join("Contents/MacOS/thing"), "program").unwrap();
    fs::set_permissions(src.join("Contents/MacOS/thing"), fs::Permissions::from_mode(0o775)).unwrap();
    fs::set_permissions(src.join("Contents"), fs::Permissions::from_mode(0o777)).unwrap();
    symlink("Contents/MacOS/thing", src.join("thing")).unwrap();
    let when = UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_789);
    fs::File::open(src.join("Contents/Info.plist"))
        .unwrap()
        .set_modified(when)
        .unwrap();
    // what is there already goes
    let dest = d.join("mnt/Library/GPUBundles/Thing.bundle");
    fs::create_dir_all(dest.join("old")).unwrap();
    fs::write(dest.join("old/stale"), "x").unwrap();

    let said = copy_into(&src, "/Library/GPUBundles/Thing.bundle", &d.join("mnt"), me(&d)).unwrap();
    assert_eq!(
        said,
        format!("copied {} -> /Library/GPUBundles/Thing.bundle", src.display())
    );
    assert!(!dest.join("old").exists());
    assert_eq!(fs::read_to_string(dest.join("Contents/Info.plist")).unwrap(), "info");
    assert_eq!(
        fs::read_to_string(dest.join("Contents/MacOS/thing")).unwrap(),
        "program"
    );
    assert_eq!(
        mode(&dest.join("Contents/MacOS/thing")),
        0o755,
        "group and other write cleared"
    );
    assert_eq!(mode(&dest.join("Contents")), 0o755);
    assert_eq!(
        fs::read_link(dest.join("thing")).unwrap(),
        Path::new("Contents/MacOS/thing")
    );
    assert_eq!(
        fs::metadata(dest.join("Contents/Info.plist"))
            .unwrap()
            .modified()
            .unwrap(),
        when,
        "times kept"
    );
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_file_replaces_a_tree_and_dest_must_be_absolute_in_a_system_volume() {
    let d = scratch("file");
    let src = d.join("beringia.html");
    fs::write(&src, "<html>").unwrap();
    fs::set_permissions(&src, fs::Permissions::from_mode(0o666)).unwrap();
    fs::create_dir_all(d.join("mnt/Users/Shared/beringia.html/inner")).unwrap();
    copy_into(&src, "/Users/Shared/beringia.html", &d.join("mnt"), me(&d)).unwrap();
    let dest = d.join("mnt/Users/Shared/beringia.html");
    assert_eq!(fs::read_to_string(&dest).unwrap(), "<html>");
    assert_eq!(mode(&dest), 0o644);

    let e = copy_into(&src, "Users/x", &d.join("mnt"), me(&d)).unwrap_err();
    assert!(e.contains("absolute path without .."), "{e}");
    let e = copy_into(&src, "/Users/../etc/x", &d.join("mnt"), me(&d)).unwrap_err();
    assert!(e.contains("absolute path without .."), "{e}");
    let e = copy_into(&src, "/x", &d, me(&d)).unwrap_err();
    assert!(e.contains("does not look like a mounted system volume"), "{e}");
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn the_channel_daemon_is_the_program_and_plistlibs_property_list() {
    assert_eq!(chand_plist("beringia"), PLISTLIB);
    let d = scratch("chand");
    let prog = d.join("beringia-chand");
    fs::write(&prog, [0xcf, 0xfa, 0xed, 0xfe, 7, 0, 0, 1]).unwrap();
    let said = chan_daemon(&prog, &d.join("mnt"), "beringia", me(&d)).unwrap();
    assert_eq!(
        said,
        "chan-daemon: org.beringia.chand -> /usr/local/libexec/beringia/beringia-chand, sessions as beringia, log \
         /var/tmp/org.beringia.chand.log"
    );
    let installed = d.join("mnt/usr/local/libexec/beringia/beringia-chand");
    assert_eq!(fs::read(&installed).unwrap(), fs::read(&prog).unwrap());
    assert_eq!(mode(&installed), 0o755);
    let plist = d.join("mnt/Library/LaunchDaemons/org.beringia.chand.plist");
    assert_eq!(fs::read_to_string(&plist).unwrap(), PLISTLIB);
    assert_eq!(mode(&plist), 0o644);

    let other = chan_daemon(&prog, &d.join("mnt"), "admin_2", me(&d));
    assert!(other.is_ok() && fs::read_to_string(&plist).unwrap().contains("<string>admin_2</string>"));
    assert!(chan_daemon(&prog, &d.join("mnt"), "-x", me(&d))
        .unwrap_err()
        .contains("bad user name"));
    assert!(chan_daemon(&prog, &d.join("mnt"), "a b", me(&d))
        .unwrap_err()
        .contains("bad user name"));
    fs::write(&prog, "#!/bin/sh\n").unwrap();
    assert!(chan_daemon(&prog, &d.join("mnt"), "beringia", me(&d))
        .unwrap_err()
        .contains("not a Mach-O"));
    assert!(chan_daemon(&d.join("none"), &d.join("mnt"), "beringia", me(&d))
        .unwrap_err()
        .contains("no program"));
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn the_displays_agent_is_the_program_an_aqua_launch_agent_its_grant_and_one_space() {
    let d = scratch("displays");
    let mnt = d.join("mnt");
    fs::create_dir_all(mnt.join("Users/beringia")).unwrap();
    fs::create_dir_all(mnt.join("Library/Application Support/com.apple.TCC")).unwrap();
    let db = Db::open(&mnt.join(TCC_DB), true).unwrap();
    db.query(MACOS_ACCESS, &[]).unwrap();
    let prog = d.join("beringia-displays-agent");
    fs::write(&prog, [0xcf, 0xfa, 0xed, 0xfe, 7, 0, 0, 1]).unwrap();
    let said = displays_agent(&prog, &mnt, me(&d), Some(("beringia".to_string(), me(&d)))).unwrap();
    assert_eq!(
        said.lines().collect::<Vec<_>>(),
        [
            "displays-agent: org.beringia.displays -> /usr/local/libexec/beringia/beringia-displays-agent, the user's \
             session, log /var/tmp/org.beringia.displays.log",
            "tcc: kTCCServiceAccessibility allowed for /usr/local/libexec/beringia/beringia-displays-agent (1 row, system database)",
            "spans-displays: on for beringia (1 keys)",
        ]
    );
    let installed = mnt.join("usr/local/libexec/beringia/beringia-displays-agent");
    assert_eq!(fs::read(&installed).unwrap(), fs::read(&prog).unwrap());
    assert_eq!(mode(&installed), 0o755);
    let plist = mnt.join("Library/LaunchAgents/org.beringia.displays.plist");
    assert_eq!(fs::read_to_string(&plist).unwrap(), displays_plist());
    assert_eq!(mode(&plist), 0o644);
    let p = displays_plist();
    for want in [
        "<key>LimitLoadToSessionType</key>\n\t<string>Aqua</string>",
        "<key>Label</key>\n\t<string>org.beringia.displays</string>",
        "\t\t<string>/usr/local/libexec/beringia/beringia-displays-agent</string>\n\t</array>",
        "<key>KeepAlive</key>\n\t<true/>",
        "<key>ProcessType</key>\n\t<string>Interactive</string>",
    ] {
        assert!(p.contains(want), "{want}");
    }
    let row = db
        .query(
            "SELECT client_type, auth_value, auth_reason, auth_version, quote(csreq), flags FROM access WHERE service = \
             'kTCCServiceAccessibility' AND client = '/usr/local/libexec/beringia/beringia-displays-agent'",
            &[],
        )
        .unwrap();
    assert_eq!(row, [["1", "2", "4", "1", "NULL", "0"]]);
    let spaces = mnt.join("Users/beringia/Library/Preferences/com.apple.spaces.plist");
    assert_eq!(&fs::read(&spaces).unwrap()[..8], b"bplist00");
    let v = plist::Value::from_file(&spaces).unwrap();
    assert_eq!(
        v.as_dictionary().unwrap().get("spans-displays"),
        Some(&plist::Value::Boolean(true))
    );
    assert_eq!(mode(&spaces), 0o600);
    // again: the same row, the same file
    displays_agent(&prog, &mnt, me(&d), Some(("beringia".to_string(), me(&d)))).unwrap();
    assert_eq!(db.query("SELECT count(*) FROM access", &[]).unwrap(), [["1"]]);

    fs::write(&prog, "#!/bin/sh\n").unwrap();
    assert!(
        displays_agent(&prog, &mnt, me(&d), Some(("beringia".to_string(), me(&d))))
            .unwrap_err()
            .contains("not a Mach-O")
    );
    assert!(
        displays_agent(&d.join("none"), &mnt, me(&d), Some(("beringia".to_string(), me(&d))))
            .unwrap_err()
            .contains("cargo xtask macos")
    );
    fs::remove_dir_all(&d).unwrap();
}

/// An image that has not booted: macOS makes the TCC database at its first boot and the account in its own setup.
#[test]
fn the_displays_agent_goes_in_before_a_first_boot() {
    let d = scratch("displays-first");
    let mnt = d.join("mnt");
    fs::create_dir_all(mnt.join("Users")).unwrap();
    let prog = d.join("beringia-displays-agent");
    fs::write(&prog, [0xcf, 0xfa, 0xed, 0xfe, 7, 0, 0, 1]).unwrap();
    let said = displays_agent(&prog, &mnt, me(&d), None).unwrap();
    assert_eq!(
        said.lines().collect::<Vec<_>>(),
        [
            "displays-agent: org.beringia.displays -> /usr/local/libexec/beringia/beringia-displays-agent, the user's \
             session, log /var/tmp/org.beringia.displays.log",
            "grant pending: no TCC database yet (granted on the next start)",
            "spans-displays pending: no account yet (set on the next start)",
        ]
    );
    assert!(mnt.join("usr/local/libexec/beringia/beringia-displays-agent").is_file());
    assert_eq!(
        fs::read_to_string(mnt.join("Library/LaunchAgents/org.beringia.displays.plist")).unwrap(),
        displays_plist()
    );
    // nothing made that macOS makes itself
    assert!(!mnt.join(TCC_DB).exists());
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn the_grant_is_made_once_the_database_exists() {
    let d = scratch("displays-later");
    let mnt = d.join("mnt");
    fs::create_dir_all(mnt.join("Users/ada")).unwrap();
    let prog = d.join("beringia-displays-agent");
    fs::write(&prog, [0xcf, 0xfa, 0xed, 0xfe, 7, 0, 0, 1]).unwrap();
    let ada = || Some(("ada".to_string(), me(&d)));
    // the account is there, the database not yet: the Spaces are set, the grant waits
    let said = displays_agent(&prog, &mnt, me(&d), ada()).unwrap();
    assert!(said.contains("grant pending: no TCC database yet"), "{said}");
    assert!(said.contains("spans-displays: on for ada (1 keys)"), "{said}");
    fs::create_dir_all(mnt.join("Library/Application Support/com.apple.TCC")).unwrap();
    let db = Db::open(&mnt.join(TCC_DB), true).unwrap();
    db.query(MACOS_ACCESS, &[]).unwrap();
    let said = displays_agent(&prog, &mnt, me(&d), ada()).unwrap();
    assert!(said.contains("tcc: kTCCServiceAccessibility allowed for"), "{said}");
    assert_eq!(db.query("SELECT count(*) FROM access", &[]).unwrap(), [["1"]]);
    // an account whose home is not there (a record without a home yet) does not fail the start
    let said = displays_agent(&prog, &mnt, me(&d), Some(("grace".to_string(), me(&d)))).unwrap();
    assert!(said.contains("spans-displays pending: no home of grace yet"), "{said}");
    let said = displays_agent(&prog, &mnt, me(&d), Some(("../ada".to_string(), me(&d)))).unwrap();
    assert!(
        said.contains("spans-displays skipped: the account's name \"../ada\""),
        "{said}"
    );
    // a preference file of the user's that cannot be read is left alone, and the start goes on
    fs::write(
        mnt.join("Users/ada/Library/Preferences/com.apple.spaces.plist"),
        b"garbage",
    )
    .unwrap();
    let said = displays_agent(&prog, &mnt, me(&d), ada()).unwrap();
    assert!(said.contains("spans-displays skipped: "), "{said}");
    assert_eq!(
        fs::read(mnt.join("Users/ada/Library/Preferences/com.apple.spaces.plist")).unwrap(),
        b"garbage"
    );
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn the_channels_sessions_run_as_the_account_and_as_root_while_there_is_none() {
    use beringia_image::patch::session_user;
    let who = Owner { uid: 501, gid: 20 };
    assert_eq!(session_user(Some(("ada".to_string(), who))), "ada");
    assert_eq!(session_user(None), "root");
    assert_eq!(session_user(Some(("ada l".to_string(), who))), "root");
}

/// The account macOS's own setup made is found by its uid; the system's accounts (below 501) are not it.
#[test]
fn the_account_is_found_by_uid_and_odd_names_are_kept() {
    use beringia_image::account::find;
    let d = scratch("find");
    let mnt = d.join("mnt");
    let users = mnt.join("private/var/db/dslocal/nodes/Default/users");
    assert_eq!(find(&mnt), Ok(None), "no directory of users at all");
    fs::create_dir_all(&users).unwrap();
    let record = |file: &str, name: &str, uid: &str, gid: &str| {
        let mut r = plist::Dictionary::new();
        for (k, v) in [("name", name), ("uid", uid), ("gid", gid)] {
            r.insert(k.into(), plist::Value::Array(vec![plist::Value::String(v.into())]));
        }
        plist::Value::Dictionary(r).to_file_binary(users.join(file)).unwrap();
    };
    record("root.plist", "root", "0", "0");
    record("_mbsetupuser.plist", "_mbsetupuser", "248", "248");
    record("nobody.plist", "nobody", "4294967294", "4294967294");
    assert_eq!(find(&mnt), Ok(None), "only the system's accounts");
    record("second.plist", "second", "502", "20");
    record("ada.lovelace-2.plist", "ada.lovelace-2", "501", "20");
    assert_eq!(
        find(&mnt),
        Ok(Some(("ada.lovelace-2".to_string(), Owner { uid: 501, gid: 20 })))
    );
    // a name with a space (a record made by hand): kept as it is, not cut
    fs::remove_file(users.join("ada.lovelace-2.plist")).unwrap();
    record("ada l.plist", "ada l", "501", "20");
    assert_eq!(find(&mnt), Ok(Some(("ada l".to_string(), Owner { uid: 501, gid: 20 }))));
    // a record that cannot be read is passed over: it must not fail every start of the user's own system
    fs::write(users.join("broken.plist"), b"garbage").unwrap();
    assert_eq!(find(&mnt), Ok(Some(("ada l".to_string(), Owner { uid: 501, gid: 20 }))));
    fs::remove_dir_all(&d).unwrap();
}

/// macOS 26's access table (sqlite3 TCC.db .schema), as tccd makes it.
const MACOS_ACCESS: &str = "CREATE TABLE access (service TEXT NOT NULL, client TEXT NOT NULL, client_type INTEGER NOT \
     NULL, auth_value INTEGER NOT NULL, auth_reason INTEGER NOT NULL, auth_version INTEGER NOT NULL, csreq BLOB, \
     policy_id INTEGER, indirect_object_identifier_type INTEGER, indirect_object_identifier TEXT NOT NULL DEFAULT \
     'UNUSED', indirect_object_code_identity BLOB, flags INTEGER, last_modified INTEGER NOT NULL DEFAULT \
     (CAST(strftime('%s','now') AS INTEGER)), pid INTEGER, pid_version INTEGER, boot_uuid TEXT NOT NULL DEFAULT \
     'UNUSED', last_reminded INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (service, client, client_type, \
     indirect_object_identifier))";

#[test]
fn a_grant_needs_the_database_and_its_table_and_spans_keeps_the_other_preferences() {
    let d = scratch("tcc");
    let mnt = d.join("mnt");
    let e = tcc_grant(&mnt, "kTCCServiceAccessibility", "/x").unwrap_err();
    assert!(e.contains("no TCC database"), "{e}");
    fs::create_dir_all(mnt.join("Library/Application Support/com.apple.TCC")).unwrap();
    Db::open(&mnt.join(TCC_DB), true)
        .unwrap()
        .query("CREATE TABLE access (service TEXT)", &[])
        .unwrap();
    let e = tcc_grant(&mnt, "kTCCServiceAccessibility", "/x").unwrap_err();
    assert!(e.contains("unexpected access table"), "{e}");
    assert!(tcc_grant(&mnt, "Accessibility", "/x")
        .unwrap_err()
        .contains("bad service"));
    assert!(tcc_grant(&mnt, "kTCCServiceAccessibility", "x")
        .unwrap_err()
        .contains("bad service"));

    assert!(spans_displays(&mnt, "beringia", me(&d))
        .unwrap_err()
        .contains("no account"));
    let prefs = mnt.join("Users/beringia/Library/Preferences");
    fs::create_dir_all(&prefs).unwrap();
    let mut old = plist::Dictionary::new();
    old.insert("SpacesDisplayConfiguration".into(), plist::Value::Integer(7.into()));
    old.insert("spans-displays".into(), plist::Value::Boolean(false));
    plist::Value::Dictionary(old)
        .to_file_binary(prefs.join("com.apple.spaces.plist"))
        .unwrap();
    assert_eq!(
        spans_displays(&mnt, "beringia", me(&d)).unwrap(),
        "spans-displays: on for beringia (2 keys)"
    );
    let v = plist::Value::from_file(prefs.join("com.apple.spaces.plist")).unwrap();
    let v = v.as_dictionary().unwrap();
    assert_eq!(
        v.get("SpacesDisplayConfiguration"),
        Some(&plist::Value::Integer(7.into()))
    );
    assert_eq!(v.get("spans-displays"), Some(&plist::Value::Boolean(true)));
    fs::remove_dir_all(&d).unwrap();
}

/// fs-mount and windows-share: the folders are the image's account's (the one its user made, or the warmed image's
/// beringia) unless one is named; none yet is an error that says when to come back.
#[test]
fn the_folders_are_the_images_accounts_unless_one_is_named() {
    use beringia_image::patch::folders_user;
    let who = Owner { uid: 501, gid: 20 };
    assert_eq!(folders_user(None, Some(("ada".to_string(), who))).unwrap(), "ada");
    assert_eq!(
        folders_user(Some("grace".to_string()), Some(("ada".to_string(), who))).unwrap(),
        "grace"
    );
    assert_eq!(folders_user(Some("grace".to_string()), None).unwrap(), "grace");
    let e = folders_user(None, None).unwrap_err();
    assert!(e.contains("no account in the image yet"), "{e}");
    assert!(e.contains("finish macOS's setup"), "{e}");
}
