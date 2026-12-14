// SPDX-License-Identifier: GPL-2.0-only
//! `beringia image patch launchd-disabled|hosted-settings|remote-login|gui-user` on a stand-in mounted image, owned by
//! the test's own user (root:wheel and the account's in a real image): what tools/disk/launchd-disabled.py,
//! hosted-settings.py, remote-login.py and gui-user.py did. The expected hashes are Python's (hashlib, uuid).
#![cfg(unix)]
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use beringia_image::account::{account_guid, gui_user, kcpassword, pbkdf2_sha512, uuid5_dns, Account, Owners, DEFAULT};
use beringia_image::patch::Owner;
use beringia_image::settings::{
    hosted_settings, launchd_disabled, overrides_path, overrides_summary, public_keys, remote_login, SPIN_AGENTS,
};
use plist::{Dictionary, Value};

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("beringia-settings-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("mnt/System/Library")).unwrap();
    fs::create_dir_all(d.join("mnt/private/var/db/dslocal/nodes/Default/users")).unwrap();
    fs::create_dir_all(d.join("mnt/private/var/db/dslocal/nodes/Default/groups")).unwrap();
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

fn dict(p: &Path) -> Dictionary {
    Value::from_file(p).unwrap().into_dictionary().unwrap()
}

fn strings(d: &Dictionary, k: &str) -> Vec<String> {
    d.get(k)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_string().map(str::to_string)).collect())
        .unwrap_or_default()
}

#[test]
fn an_override_keeps_the_files_format_and_undo_leaves_nothing() {
    let d = scratch("overrides");
    let m = d.join("mnt");
    let path = overrides_path(&m, None);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut old = Dictionary::new();
    old.insert("com.apple.old".into(), Value::Boolean(true));
    Value::Dictionary(old).to_file_binary(&path).unwrap();

    let got = launchd_disabled(
        &m,
        &["com.apple.bluetoothd", "com.apple.cloudd"],
        Some(true),
        None,
        me(&d),
    )
    .unwrap();
    assert!(
        fs::read(&path).unwrap().starts_with(b"bplist"),
        "the binary file stays binary"
    );
    assert_eq!(got.len(), 3);
    assert_eq!(mode(&path), 0o644);
    assert_eq!(
        overrides_summary(&m, None, &got),
        "disabled.plist: disabled ['com.apple.bluetoothd', 'com.apple.cloudd', 'com.apple.old'], enabled []"
    );
    launchd_disabled(&m, &["com.openssh.sshd"], Some(false), None, me(&d)).unwrap();
    assert_eq!(dict(&path).get("com.openssh.sshd"), Some(&Value::Boolean(false)));
    launchd_disabled(
        &m,
        &[
            "com.apple.bluetoothd",
            "com.apple.cloudd",
            "com.apple.old",
            "com.openssh.sshd",
        ],
        None,
        None,
        me(&d),
    )
    .unwrap();
    assert!(!path.exists(), "no overrides: no file, as launchd reads a missing one");

    let user = overrides_path(&m, Some(501));
    assert!(user.ends_with("private/var/db/com.apple.xpc.launchd/disabled.501.plist"));
    launchd_disabled(&m, &["com.apple.tipsd"], Some(true), Some(501), me(&d)).unwrap();
    assert!(
        fs::read_to_string(&user).unwrap().starts_with("<?xml"),
        "a new file is XML"
    );
    assert!(launchd_disabled(&d.join("nothing"), &["x"], Some(true), None, me(&d)).is_err());
}

#[test]
fn hosted_settings_write_the_hosted_machines_settings_once() {
    let d = scratch("hosted");
    let m = d.join("mnt");
    fs::create_dir_all(m.join("private/etc")).unwrap();
    fs::write(
        m.join("private/etc/sysctl.conf"),
        "kern.x=1\nkern.memorystatus_highwater_enabled=1\n",
    )
    .unwrap();
    // A disabled agent takes its Mach services with it: only the two that retry the missing Bluetooth service
    // (siriactionsd's Control Center extensions ended fatally in runs 20261212-124954, 20261212-063731).
    assert_eq!(SPIN_AGENTS, ["com.apple.ContextStoreAgent", "com.apple.tipsd"]);
    for _ in 0..2 {
        hosted_settings(&m, false, me(&d)).unwrap();
    }
    assert_eq!(
        fs::read_to_string(m.join("private/etc/sysctl.conf")).unwrap(),
        "kern.x=1\nkern.memorystatus_highwater_enabled=0\n"
    );
    let kb = dict(&m.join("Library/Preferences/com.apple.keyboardtype.plist"));
    let types = kb.get("keyboardtype").unwrap().as_dictionary().unwrap();
    assert_eq!(types.get("1-4617-0").and_then(Value::as_signed_integer), Some(40));
    let awake = dict(&m.join("Library/LaunchDaemons/org.beringia.awake.plist"));
    assert_eq!(
        strings(&awake, "ProgramArguments"),
        [
            "/usr/bin/pmset",
            "-a",
            "displaysleep",
            "0",
            "sleep",
            "0",
            "disksleep",
            "0"
        ]
    );
    let nosaver = dict(&m.join("Library/LaunchAgents/org.beringia.nosaver.plist"));
    assert_eq!(
        nosaver.get("LimitLoadToSessionType").and_then(Value::as_string),
        Some("Aqua")
    );
    let off = dict(&overrides_path(&m, Some(501)));
    let mut keys: Vec<&String> = off.keys().collect();
    keys.sort();
    assert_eq!(keys, ["com.apple.ContextStoreAgent", "com.apple.tipsd"]);
    hosted_settings(&m, true, me(&d)).unwrap();
    assert!(dict(&overrides_path(&m, Some(501))).contains_key("com.apple.iconservicesagent"));
}

fn template(d: &Path, root: &Path) {
    let t = root.join("System/Library/User Template/Non_localized/Library");
    fs::create_dir_all(&t).unwrap();
    fs::write(t.join("from-template"), "t").unwrap();
    let cs = root.join("System/Library/CoreServices");
    fs::create_dir_all(&cs).unwrap();
    let mut sv = Dictionary::new();
    sv.insert("ProductVersion".into(), Value::String("26.5.1".into()));
    sv.insert("ProductBuildVersion".into(), Value::String("25F80".into()));
    Value::Dictionary(sv)
        .to_file_xml(cs.join("SystemVersion.plist"))
        .unwrap();
    let _ = d;
}

#[test]
fn the_password_hash_and_the_ids_are_pythons() {
    // hashlib.pbkdf2_hmac('sha512', b'password', b'salt', 2, 64)
    let h: String = pbkdf2_sha512(b"password", b"salt", 2, 64)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(h, "e1d9c16aa681708a45f5c7c4e215ceb66e011a2e9f0040713f18aefdb866d53cf76cab2868a39b9f7840edce4fef5a82be67335c77a6068e04112754f27ccf4e");
    // gui-user's own: 45000 rounds, 128 bytes (two blocks)
    let h: String = pbkdf2_sha512(b"beringia", b"0123456789abcdef0123456789abcdef", 45000, 128)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(h, "0cf63e1762ebd266472d90e068f64211943e2b292e2edf237ecbf13714b1b91818f4cd36df663052159b775f4ac6f4496227ebfc72cb3cca2c02edb73040c3bd243cbcc0882f1eb7a1f838f2c44c765d3051922b0452acceade9d963f15b1f760b9fdb6a481978000689ef2fb84cf9e9b8e021854818b57d62d0c48e597a7cd3");
    // str(uuid.uuid5(uuid.NAMESPACE_DNS, 'beringia.user.beringia')).upper(): the golden account's GeneratedUID
    assert_eq!(account_guid("beringia"), "CEBC1E7B-4B07-5EFA-9EB4-DBEF2215F52A");
    assert_eq!(
        uuid5_dns("beringia.user.tester"),
        "D89A18D1-552B-5024-AC16-D4CC2A6B236C"
    );
    let kc: String = kcpassword("beringia").iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(kc, "1fec204abcdbb48ba3b91f7d");
}

#[test]
fn gui_user_makes_the_account_with_automatic_login_and_a_home_from_the_template() {
    let d = scratch("account");
    let m = d.join("mnt");
    template(&d, &m);
    let owners = Owners {
        system: me(&d),
        home: me(&d),
    };
    let said = gui_user(&m, None, &DEFAULT, owners).unwrap();
    assert_eq!(
        said,
        "gui-user: beringia (501), admin, automatic login, home from the template, classic scroll direction"
    );
    let nodes = m.join("private/var/db/dslocal/nodes/Default");
    let user = dict(&nodes.join("users/beringia.plist"));
    assert_eq!(mode(&nodes.join("users/beringia.plist")), 0o600);
    assert_eq!(strings(&user, "uid"), ["501"]);
    assert_eq!(strings(&user, "home"), ["/Users/beringia"]);
    assert_eq!(strings(&user, "generateduid"), ["CEBC1E7B-4B07-5EFA-9EB4-DBEF2215F52A"]);
    // the shadow hash verifies the password, as opendirectoryd checks it
    let shadow = user.get("ShadowHashData").unwrap().as_array().unwrap()[0]
        .as_data()
        .unwrap();
    let shadow = Value::from_reader(std::io::Cursor::new(shadow)).unwrap();
    let p = shadow
        .as_dictionary()
        .unwrap()
        .get("SALTED-SHA512-PBKDF2")
        .unwrap()
        .as_dictionary()
        .unwrap();
    let salt = p.get("salt").unwrap().as_data().unwrap();
    assert_eq!(salt.len(), 32);
    assert_eq!(p.get("iterations").and_then(Value::as_signed_integer), Some(45000));
    assert_eq!(
        p.get("entropy").unwrap().as_data().unwrap(),
        pbkdf2_sha512(b"beringia", salt, 45000, 128).as_slice()
    );
    for g in ["admin", "staff"] {
        let g = dict(&nodes.join(format!("groups/{g}.plist")));
        assert_eq!(strings(&g, "users"), ["beringia"]);
        assert_eq!(strings(&g, "groupmembers"), ["CEBC1E7B-4B07-5EFA-9EB4-DBEF2215F52A"]);
    }
    let lw = dict(&m.join("Library/Preferences/com.apple.loginwindow.plist"));
    assert_eq!(lw.get("autoLoginUser").and_then(Value::as_string), Some("beringia"));
    assert_eq!(lw.get("autoLoginUserUID").and_then(Value::as_signed_integer), Some(501));
    assert_eq!(
        fs::read(m.join("private/etc/kcpassword")).unwrap(),
        kcpassword("beringia")
    );
    assert_eq!(mode(&m.join("private/etc/kcpassword")), 0o600);
    assert!(m.join("private/var/db/.AppleSetupDone").is_file());
    let home = m.join("Users/beringia");
    assert_eq!(mode(&home), 0o755);
    assert!(home.join("Library/from-template").is_file());
    assert!(home.join(".skipbuddy").is_file());
    let sa = dict(&home.join("Library/Preferences/com.apple.SetupAssistant.plist"));
    assert_eq!(
        sa.get("LastSeenBuddyBuildVersion").and_then(Value::as_string),
        Some("25F80")
    );
    assert_eq!(
        sa.get("PreviousSystemVersion").and_then(Value::as_string),
        Some("26.5.1")
    );
    assert_eq!(sa.get("DidSeePrivacy"), Some(&Value::Boolean(true)));
    let g = dict(&home.join("Library/Preferences/.GlobalPreferences.plist"));
    assert_eq!(g.get("com.apple.swipescrolldirection"), Some(&Value::Boolean(false)));
    assert_eq!(g.get("WebKit2GPUProcessForDOMRendering"), Some(&Value::Boolean(true)));

    // again: the groups do not grow, the home is kept
    gui_user(&m, None, &DEFAULT, owners).unwrap();
    assert_eq!(strings(&dict(&nodes.join("groups/admin.plist")), "users"), ["beringia"]);
}

#[test]
fn gui_user_reads_the_template_from_the_system_volume_beside_a_data_volume() {
    let d = scratch("data-volume");
    let (data, system) = (d.join("mnt"), d.join("system"));
    fs::remove_dir_all(data.join("System")).unwrap();
    template(&d, &system);
    let owners = Owners {
        system: me(&d),
        home: me(&d),
    };
    let a = Account {
        name: "tester",
        password: "pw",
        uid: 502,
    };
    let err = gui_user(&data, None, &a, owners).unwrap_err();
    assert!(err.starts_with("no user template at"), "{err}");
    gui_user(&data, Some(&system), &a, owners).unwrap();
    assert!(data.join("Users/tester/Library/from-template").is_file());
    assert!(
        !data.join("System").exists(),
        "nothing written beside the Data volume's own folders"
    );
    let user = dict(&data.join("private/var/db/dslocal/nodes/Default/users/tester.plist"));
    assert_eq!(strings(&user, "generateduid"), ["D89A18D1-552B-5024-AC16-D4CC2A6B236C"]);
    assert!(gui_user(&data, Some(&system), &Account { name: "a b", ..a }, owners).is_err());
}

#[test]
fn remote_login_enables_sshd_and_with_a_key_takes_keys_only() {
    let d = scratch("remote");
    let m = d.join("mnt");
    template(&d, &m);
    fs::create_dir_all(m.join("private/etc/ssh/sshd_config.d")).unwrap();
    let owners = Owners {
        system: me(&d),
        home: me(&d),
    };
    let key = d.join("id.pub");
    fs::write(&key, "ssh-ed25519 AAAAC3Nza tester@host\n").unwrap();
    // no account yet: a key has nowhere to go
    assert!(remote_login(&m, Some(&key), false, "beringia", me(&d), Some(me(&d)))
        .unwrap_err()
        .contains("no account beringia"));
    gui_user(&m, None, &DEFAULT, owners).unwrap();
    let groups = m.join("private/var/db/dslocal/nodes/Default/groups");
    let mut g = Dictionary::new();
    g.insert(
        "name".into(),
        Value::Array(vec![Value::String("com.apple.access_ssh".into())]),
    );
    Value::Dictionary(g)
        .to_file_binary(groups.join("com.apple.access_ssh.plist"))
        .unwrap();

    let said = remote_login(&m, Some(&key), false, "beringia", me(&d), Some(me(&d))).unwrap();
    assert_eq!(
        said,
        "remote-login: sshd enabled, keys only, beringia in com.apple.access_ssh, 1 key(s) for beringia"
    );
    assert_eq!(
        dict(&overrides_path(&m, None)).get("com.openssh.sshd"),
        Some(&Value::Boolean(false))
    );
    let dropin = m.join("private/etc/ssh/sshd_config.d/050-beringia-keys-only.conf");
    assert!(fs::read_to_string(&dropin)
        .unwrap()
        .contains("PasswordAuthentication no"));
    let auth = m.join("Users/beringia/.ssh/authorized_keys");
    assert_eq!(
        fs::read_to_string(&auth).unwrap(),
        "ssh-ed25519 AAAAC3Nza tester@host\n"
    );
    assert_eq!((mode(&auth), mode(auth.parent().unwrap())), (0o600, 0o700));
    let g = dict(&groups.join("com.apple.access_ssh.plist"));
    assert_eq!(strings(&g, "users"), ["beringia"]);
    assert_eq!(mode(&groups.join("com.apple.access_ssh.plist")), 0o600);
    // again: the key is there already
    assert!(remote_login(&m, Some(&key), false, "beringia", me(&d), Some(me(&d)))
        .unwrap()
        .ends_with("0 key(s) for beringia"));
    // passwords allowed: the drop-in of the earlier run goes
    remote_login(&m, Some(&key), true, "beringia", me(&d), Some(me(&d))).unwrap();
    assert!(!dropin.exists());

    let private = d.join("id");
    fs::write(&private, "-----BEGIN OPENSSH PRIVATE KEY-----\n").unwrap();
    assert!(public_keys(&private).unwrap_err().contains("holds a private key"));
    fs::write(&private, "not a key\n").unwrap();
    assert!(public_keys(&private)
        .unwrap_err()
        .contains("is not an OpenSSH public key file"));
    fs::set_permissions(&private, fs::Permissions::from_mode(0o600)).unwrap();
}
