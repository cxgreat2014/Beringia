// SPDX-License-Identifier: GPL-2.0-only
//! The Darwin tools, argument by argument: what each invocation comes to, nothing run.
use super::*;
use serde_json::json;

fn config() -> Json {
    json!({
        "sdk": "/sdk/iPhoneOS.sdk",
        "sdk_version": "26.5",
        "clang": "/llvm/bin/clang",
        "clangxx": "/llvm/bin/clang++",
        "ld": "/tc/bin/x86_64-apple-darwin-ld",
        "tools": {"clang": "/tc/binx86/target-clang", "nm": "/tc/bin/nm", "python3": null},
        "native_compile": true,
        "drop_args": ["-mno-implicit-sme"],
        "extra_args": ["-fno-caret-diagnostics", "-Wno-reserved-identifier"]
    })
}

fn v(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| s.to_string()).collect()
}

fn no_env(_: &str) -> Option<String> {
    None
}

fn exec(a: Result<Action, String>) -> Vec<String> {
    match a {
        Ok(Action::Exec(argv)) => argv,
        other => panic!("not an exec: {other:?}"),
    }
}

fn printed(a: Result<Action, String>) -> String {
    match a {
        Ok(Action::Print(b)) => String::from_utf8(b).unwrap(),
        other => panic!("nothing printed: {other:?}"),
    }
}

#[test]
fn a_compile_drops_options_adds_the_target_and_the_warning_option_last() {
    let got = exec(clang(
        false,
        v(&["-c", "a.c", "-mno-implicit-sme", "-o", "a.o"]),
        &config(),
        &no_env,
    ));
    assert_eq!(
        got,
        v(&[
            "/llvm/bin/clang",
            "-fno-caret-diagnostics",
            "-Wno-reserved-identifier",
            "-target",
            "arm64-apple-ios16.0",
            "-c",
            "a.c",
            "-o",
            "a.o",
            "-Wno-error=unknown-warning-option"
        ])
    );
}

#[test]
fn a_link_gets_the_linker_and_the_target_of_the_environment() {
    let env = |k: &str| (k == "GUNYAH_APPLE_TARGET").then(|| "x86_64-apple-macos26.0".to_string());
    let got = exec(clang(true, v(&["a.o", "-o", "a"]), &config(), &env));
    assert_eq!(
        got,
        v(&[
            "/llvm/bin/clang++",
            "-fno-caret-diagnostics",
            "-Wno-reserved-identifier",
            "-target",
            "x86_64-apple-macos26.0",
            "-fuse-ld=/tc/bin/x86_64-apple-darwin-ld",
            "a.o",
            "-o",
            "a"
        ])
    );
}

#[test]
fn a_target_given_is_kept_and_every_compile_only_option_counts() {
    for t in [&["-target", "x"][..], &["--target", "x"], &["--target=x"]] {
        let got = exec(clang(false, [v(t), v(&["-c", "a.c"])].concat(), &config(), &no_env));
        assert_eq!(got.iter().filter(|a| a.contains("target")).count(), 1, "{got:?}");
        assert!(!got.contains(&"arm64-apple-ios16.0".to_string()));
    }
    for only in ["-c", "-E", "-S", "-fsyntax-only", "--version", "-v"] {
        let got = exec(clang(false, v(&[only]), &config(), &no_env));
        assert_eq!(got.last().unwrap(), "-Wno-error=unknown-warning-option", "{only}");
        assert!(!got.iter().any(|a| a.starts_with("-fuse-ld")), "{only}");
    }
    // a missing linker matters only to a link
    let mut c = config();
    c.as_object_mut().unwrap().remove("ld");
    assert!(clang(false, v(&["-c", "a.c"]), &c, &no_env).is_ok());
    assert_eq!(clang(false, v(&["a.o"]), &c, &no_env), Err("'ld'".into()));
}

#[test]
fn ccache_takes_a_compile_and_the_driver_writes_its_record() {
    let env = |k: &str| (k == "MACOS_CCACHE").then(|| "/usr/bin/ccache".to_string());
    let got = clang(false, v(&["-c", "a.c", "-MJ", "a.json", "-o", "a.o"]), &config(), &env).unwrap();
    let base = v(&[
        "/llvm/bin/clang",
        "-fno-caret-diagnostics",
        "-Wno-reserved-identifier",
        "-target",
        "arm64-apple-ios16.0",
    ]);
    let tail = v(&["-Wno-error=unknown-warning-option"]);
    assert_eq!(
        got,
        Action::RecordThenExec {
            driver: [
                base.clone(),
                v(&["-c", "a.c", "-MJ", "a.json", "-o", "a.o"]),
                tail.clone(),
                v(&["-fdriver-only"])
            ]
            .concat(),
            record: PathBuf::from("a.json"),
            exec: [
                v(&["/usr/bin/ccache"]),
                base.clone(),
                v(&["-c", "a.c", "-o", "a.o"]),
                tail.clone()
            ]
            .concat(),
        }
    );
    // -MJFILE in one argument
    let Ok(Action::RecordThenExec { record, .. }) = clang(false, v(&["-c", "-MJb.json"]), &config(), &env) else {
        panic!()
    };
    assert_eq!(record, PathBuf::from("b.json"));
    // no record: straight through ccache; a preprocessing run (-E, no -c) and an empty MACOS_CCACHE not at all
    let got = exec(clang(false, v(&["-c", "a.c"]), &config(), &env));
    assert_eq!(got[..2], v(&["/usr/bin/ccache", "/llvm/bin/clang"]));
    let got = exec(clang(false, v(&["-E", "a.c"]), &config(), &env));
    assert_eq!(got[0], "/llvm/bin/clang");
    let empty = |k: &str| (k == "MACOS_CCACHE").then(String::new);
    assert_eq!(
        exec(clang(false, v(&["-c", "a.c"]), &config(), &empty))[0],
        "/llvm/bin/clang"
    );
    assert!(clang(false, v(&["-c", "a.c", "-MJ"]), &config(), &env).is_err());
}

#[test]
fn darling_s_compiler_is_refused_where_darwin_tool_py_would_have_used_it() {
    let mut c = config();
    c["native_compile"] = json!(false);
    c["appleclang"] = json!({"container": "x"});
    assert!(clang(false, v(&["-c", "a.c"]), &c, &no_env).is_err());
    // a link never went to Darling
    assert!(clang(false, v(&["a.o"]), &c, &no_env).is_ok());
}

#[test]
fn the_record_loses_the_driver_only_option() {
    let r = plist::replace_all(
        br#"["clang", "-fdriver-only", "-c", "-fdriver-only", "x"]"#,
        b"\"-fdriver-only\", ",
        b"",
    );
    assert_eq!(r, br#"["clang", "-c", "x"]"#);
}

#[test]
fn trace_lines_skip_compiles() {
    assert_eq!(
        trace_line(&v(&["/ld", "a.o", "-o", "a"])),
        Some("/ld a.o -o a\n".into())
    );
    assert_eq!(trace_line(&v(&["/clang", "-c", "a.c"])), None);
    // only an argument that is -c: -cc1 and the like are traced
    assert!(trace_line(&v(&["/clang", "-cc1"])).is_some());
}

#[test]
fn xcrun_answers_for_the_sdk_and_finds_tools() {
    let c = config();
    for args in [
        &["--show-sdk-path"][..],
        &["-show-sdk-path"],
        &["-sdk", "macosx", "--show-sdk-path"],
        &["-verbose", "-sdk", "iphoneos", "-show-sdk-path"],
    ] {
        assert_eq!(printed(xcrun(v(args), &c)), "/sdk/iPhoneOS.sdk\n", "{args:?}");
    }
    assert_eq!(
        printed(xcrun(v(&["-sdk", "macosx", "-show-sdk-version"]), &c)),
        "26.5\n"
    );
    assert_eq!(printed(xcrun(v(&["--show-sdk-version"]), &c)), "26.5\n");
    assert_eq!(printed(xcrun(v(&["-find", "nm"]), &c)), "/tc/bin/nm\n");
    assert_eq!(printed(xcrun(v(&["--find", "python3"]), &c)), "None\n");
    assert_eq!(xcrun(v(&["-find", "nope"]), &c), Err("'nope'".into()));
    assert_eq!(xcrun(v(&["-find"]), &c), Err("Invalid tool lookup".into()));
    assert_eq!(
        exec(xcrun(v(&["-sdk", "/sdk/iPhoneOS.sdk", "nm", "-g", "x.o"]), &c)),
        v(&["/tc/bin/nm", "-g", "x.o"])
    );
    assert_eq!(
        exec(xcrun(v(&["dwarfdump", "--debug-info", "k"]), &c)),
        v(&["/llvm/bin/llvm-dwarfdump", "--debug-info", "k"])
    );
    assert_eq!(exec(xcrun(v(&["c++filt"]), &c)), v(&["/llvm/bin/llvm-cxxfilt"]));
}

#[test]
fn xcrun_refuses_other_sdks_and_unknown_tools() {
    let c = config();
    assert!(xcrun(v(&["-sdk", "macosx", "nm"]), &c)
        .unwrap_err()
        .starts_with("Unsupported SDK macosx"));
    assert!(xcrun(v(&["-sdk"]), &c).is_err());
    assert_eq!(
        xcrun(v(&["lipo", "-info"]), &c),
        Err("Unsupported xcrun invocation: ['lipo', '-info']".into())
    );
    assert_eq!(
        xcrun(v(&["-verbose"]), &c),
        Err("Unsupported xcrun invocation: []".into())
    );
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("beringia-darwin-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn s(p: &Path) -> String {
    p.display().to_string()
}

#[test]
fn plutil_lints_and_converts_between_the_three_formats() {
    let d = tmp("plutil");
    let ostep = d.join("Info.plist");
    fs::write(&ostep, "{ CFBundleName = Kext; Libs = (\"com.apple.kpi\", x); N = 1; }").unwrap();
    assert_eq!(
        printed(plutil(&v(&["-lint", &s(&ostep)]))),
        format!("{}: OK\n", s(&ostep))
    );
    assert_eq!(plutil(&v(&["-lint", "-s", &s(&ostep)])), Ok(Action::Done));
    assert!(plutil(&v(&["-lint", "-s"])).is_err());
    assert!(plutil(&v(&["-lint", "a", "b"])).is_err());
    assert_eq!(
        printed(plutil(&v(&["-convert", "json", "-o", "-", &s(&ostep)]))),
        r#"{"CFBundleName": "Kext", "Libs": ["com.apple.kpi", "x"], "N": "1"}"#
    );
    // OpenStep -> binary -> XML -> JSON: the same value all the way
    let (bin, xml) = (d.join("b.plist"), d.join("x.plist"));
    assert_eq!(
        plutil(&v(&["-convert", "binary1", "-o", &s(&bin), &s(&ostep)])),
        Ok(Action::Done)
    );
    assert!(fs::read(&bin).unwrap().starts_with(b"bplist00"));
    plutil(&v(&["-convert", "xml1", "-o", &s(&xml), &s(&bin)])).unwrap();
    assert!(fs::read(&xml).unwrap().starts_with(b"<?xml"));
    assert_eq!(
        printed(plutil(&v(&["-convert", "json", "-o", "-", &s(&xml)]))),
        r#"{"CFBundleName": "Kext", "Libs": ["com.apple.kpi", "x"], "N": "1"}"#
    );
    // in place
    plutil(&v(&["-convert", "binary1", "-s", &s(&xml)])).unwrap();
    assert_eq!(fs::read(&xml).unwrap(), fs::read(&bin).unwrap());
    assert_eq!(
        plutil(&v(&["-convert", "yaml", "-o", "-", &s(&xml)])),
        Err("'yaml'".into())
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn plutil_extracts_a_raw_value_by_its_key_path() {
    let d = tmp("extract");
    let f = d.join("SDKSettings.plist");
    fs::write(
        &f,
        "{ Version = \"26.5\"; DefaultProperties = { PLATFORM_NAME = iphoneos; }; }",
    )
    .unwrap();
    let ex = |k: &str| plutil(&v(&["-extract", k, "raw", "-n", &s(&f)]));
    assert_eq!(printed(ex("Version")), "26.5");
    assert_eq!(printed(ex("DefaultProperties.PLATFORM_NAME")), "iphoneos");
    assert_eq!(ex("Nope"), Err("'Nope'".into()));
    assert!(ex("Version.x").is_err());
    assert!(ex("DefaultProperties").is_err());
    assert!(plutil(&v(&["-extract", "Version", "xml1", "-n", &s(&f)])).is_err());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn ditto_copies_a_tree_over_another_with_links_modes_and_times() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let d = tmp("ditto");
    let (src, dst) = (d.join("src"), d.join("dst"));
    fs::create_dir_all(src.join("sub")).unwrap();
    fs::write(src.join("sub/a"), "a").unwrap();
    fs::set_permissions(src.join("sub/a"), fs::Permissions::from_mode(0o750)).unwrap();
    std::os::unix::fs::symlink("sub/a", src.join("link")).unwrap();
    fs::create_dir_all(&dst).unwrap();
    fs::write(dst.join("old"), "kept").unwrap();
    assert_eq!(ditto(&v(&[&s(&src), &s(&dst)])), Ok(Action::Done));
    assert_eq!(fs::read_to_string(dst.join("sub/a")).unwrap(), "a");
    assert_eq!(fs::read_link(dst.join("link")).unwrap(), PathBuf::from("sub/a"));
    assert_eq!(fs::read_to_string(dst.join("old")).unwrap(), "kept");
    let (m1, m2) = (
        fs::metadata(src.join("sub/a")).unwrap(),
        fs::metadata(dst.join("sub/a")).unwrap(),
    );
    assert_eq!(m2.mode() & 0o7777, 0o750);
    assert_eq!((m1.mtime(), m1.mtime_nsec()), (m2.mtime(), m2.mtime_nsec()));
    // a link already there is an error, as os.symlink's
    assert!(ditto(&v(&[&s(&src), &s(&dst)])).is_err());
    // a file into a directory, a file to a path, not over itself
    ditto(&v(&[&s(&src.join("sub/a")), &s(&d)])).unwrap();
    assert_eq!(fs::read_to_string(d.join("a")).unwrap(), "a");
    ditto(&v(&[&s(&src.join("sub/a")), &s(&d.join("b"))])).unwrap();
    assert_eq!(fs::read_to_string(d.join("b")).unwrap(), "a");
    assert!(ditto(&v(&[&s(&d.join("b")), &s(&d.join("b"))])).is_err());
    assert_eq!(fs::read_to_string(d.join("b")).unwrap(), "a");
    assert!(ditto(&v(&["-V", &s(&src), &s(&dst)])).is_err());
    assert!(ditto(&v(&[&s(&src)])).is_err());
    let _ = fs::remove_dir_all(&d);
}
